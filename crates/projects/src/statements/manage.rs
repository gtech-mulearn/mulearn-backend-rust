//! `ListCreateBase` and `DetailBase` (get, delete) of `manage_views.py`,
//! for a company (`ADMIN = false`) or an Admin (`ADMIN = true`).

use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::audit::{self, Action, Entry};
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult, Message};
use platform::form::Body;
use platform::paged::{self, List};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::search::like_exact;
use platform::sql::{Arg, Where};
use serde_json::{Value, json};
use sqlx::MySqlConnection;

use super::form::{self, Deadline, Fields};
use super::rows::{self, FROM, Reader, Row};
use super::scope::{self, Company, Scope};
use super::{SOURCES, lock, not_found};
use crate::ProjectsState;
use crate::notices::{self, Notice};

/// The manage list's sorts (`SORT_FIELDS`).
pub const SORTS: SortMap = SortMap(&[
    ("title", &["ps.title"]),
    ("created_at", &["ps.created_at"]),
    ("updated_at", &["ps.updated_at"]),
    ("published_at", &["ps.published_at"]),
    ("deadline", &["ps.deadline"]),
]);

/// The search box also finds muLearn's own statements by that label.
pub fn search_terms(columns: &[&str], text: &str) -> (String, Vec<Arg>) {
    let (term, args) = platform::search::any_contains(columns, text);
    if text.to_lowercase().contains("mulearn") {
        return (format!("({term} OR ps.source = 'mulearn')"), args);
    }
    (term, args)
}

/// `?source=`: one of [`SOURCES`], whatever its case (W4-PRJ-9).
pub fn source(raw: Option<&str>) -> Option<&'static str> {
    let value = query_last(raw, "source")?.to_lowercase();
    SOURCES.into_iter().find(|s| *s == value)
}

/// The manage list's filter: the scope, then `source`, `status`,
/// `category` (case-insensitive exact), `company_id`, `community_id` and
/// the search over title, category and the company and community names.
pub fn filter(raw: Option<&str>, scope: &Scope) -> Where {
    let param = |k: &str| query_last(raw, k).filter(|v| !v.is_empty());
    let mut w = Where::default();
    let (term, args) = scope.filter();
    w.and(term, args);
    if let Some(s) = source(raw) {
        w.and("ps.source = ?", [Arg::Str(s.to_owned())]);
    }
    if let Some(status) = param("status") {
        w.and("ps.status = ?", [Arg::Str(status)]);
    }
    if let Some(category) = param("category") {
        w.and("ps.category LIKE ?", [Arg::Str(like_exact(&category))]);
    }
    if let Some(id) = param("company_id") {
        w.and("ps.company_id = ?", [Arg::Str(id)]);
    }
    if let Some(id) = param("community_id") {
        w.and("ps.community_id = ?", [Arg::Str(id)]);
    }
    if let Some(text) = PageQuery::parse(raw).search {
        let (term, args) = search_terms(&["ps.title", "ps.category", "co.name", "org.title"], &text);
        w.and(term, args);
    }
    w
}

/// `GET …/`: `{data: [S], pagination}`, newest edit first.
pub async fn list<const ADMIN: bool>(
    State(st): State<ProjectsState>,
    user: AuthUser,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user, ADMIN).await?;
    let raw = raw.as_deref();
    let select = rows::select();
    let list = List {
        count_from: FROM,
        select: &select,
        sort: SORTS,
        tiebreak: "ps.id",
        default_order: "ps.updated_at DESC, ps.id ASC",
    };
    let w = filter(raw, &scope);
    let page = list.fetch::<Row>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let mut conn = st.core.pool.acquire().await?;
    let data = rows::page(&st, &mut conn, &page.rows, Reader::Manager).await?;
    Ok(paged::respond(&data, &page.pagination))
}

/// One statement in the manage shape.
pub async fn shown(st: &ProjectsState, conn: &mut MySqlConnection, id: &str) -> ApiResult<Value> {
    let row = rows::fetch(conn, id, "TRUE", &[]).await?.ok_or_else(not_found)?;
    let mut shown = rows::page(st, conn, std::slice::from_ref(&row), Reader::Manager).await?;
    Ok(shown.pop().unwrap_or_default())
}

/// What a create links the statement to.
struct Links {
    company: Option<Company>,
    community: Option<String>,
    mention: Option<String>,
}

/// `resolve_muid`, then the admin's `resolve_company` and
/// `resolve_community`, locked for share until the insert commits.
async fn links(conn: &mut MySqlConnection, scope: &Scope, f: &Fields) -> ApiResult<Links> {
    let mention = match &f.muid {
        Some(muid) => scope::mentioned(conn, muid).await?,
        None => None,
    };
    let Scope::Company(own) = scope else {
        let company = match f.company_id.id() {
            Some(id) => Some(
                scope::verified_company(conn, id, false)
                    .await?
                    .ok_or_else(|| ApiError::NotFoundText("Verified company not found.".into()))?,
            ),
            None => None,
        };
        let community = match f.community_id.id() {
            Some(id) if scope::community(conn, id, false).await? => Some(id.to_owned()),
            Some(_) => return Err(ApiError::NotFoundText("Community not found.".into())),
            None => None,
        };
        return Ok(Links { company, community, mention });
    };
    Ok(Links { company: Some(own.clone()), community: None, mention })
}

/// `POST …/`: a Draft; "Problem statement created." with S.
pub async fn create<const ADMIN: bool>(
    State(st): State<ProjectsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user, ADMIN).await?;
    let body = Body::parse(&headers, &bytes)?;
    let f = form::read(&body, ADMIN, false, chrono::Utc::now().naive_utc())?;
    let mut tx = st.core.pool.begin().await?;
    let links = links(&mut tx, &scope, &f).await?;
    let source = match (&links.company, &links.community) {
        (Some(_), _) => "company",
        (None, Some(_)) => "community",
        (None, None) => "mulearn",
    };
    let id = uuid::Uuid::new_v4().to_string();
    let now = platform::time::now_micros();
    let deadline = match f.deadline {
        Deadline::At(t) => Some(t),
        Deadline::Keep | Deadline::Clear => None,
    };
    let skills = Value::from(f.skills.clone().unwrap_or_default()).to_string();
    let inserted = sqlx::query(
        "INSERT INTO problem_statement (id, company_id, community_id, title, description, category, skills, deadline,
                                        status, source, on_behalf_of, created_by, created_at, updated_by, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'Draft', ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(links.company.as_ref().map(|c| &c.id))
    .bind(&links.community)
    .bind(&f.title)
    .bind(&f.description)
    .bind(&f.category)
    .bind(skills)
    .bind(deadline)
    .bind(source)
    .bind(&links.mention)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await;
    match inserted {
        Err(sqlx::Error::Database(e)) if e.is_foreign_key_violation() => {
            drop(tx);
            return Err(gone_on_create(&st, links.company.as_ref(), user.id()).await?);
        }
        other => other?,
    };
    tx.commit().await?;
    let title = f.title.unwrap_or_default();
    let mut notes = Vec::new();
    if let Some(to) = links.mention {
        notes.push(Notice {
            to,
            title: "Problem statement drafted for you".into(),
            description: format!("A problem statement \"{title}\" was created on your behalf."),
        });
    }
    if let (true, Some(c)) = (ADMIN, &links.company) {
        notes.push(Notice {
            to: c.company_user_id.clone(),
            title: "Problem statement created for your company".into(),
            description: format!(
                "An admin created the problem statement \"{title}\" on behalf of {}. It is in Draft; review and publish it.",
                c.name
            ),
        });
    }
    notices::send(&st, user.id(), notes).await;
    let mut conn = st.core.pool.acquire().await?;
    let shown = shown(&st, &mut conn, &id).await?;
    Ok(envelope::ok_with(&Message::general("Problem statement created."), &shown))
}

/// Django's answer to a foreign key failure on create: the company or the
/// caller's account went away meanwhile.
async fn gone_on_create(st: &ProjectsState, company: Option<&Company>, user: &str) -> ApiResult<ApiError> {
    let exists = |sql: &'static str, id: String| async move {
        sqlx::query_scalar::<_, String>(sql).bind(id).fetch_optional(&st.core.pool).await.map(|f| f.is_some())
    };
    if let Some(c) = company
        && !exists("SELECT id FROM company WHERE id = ?", c.id.clone()).await?
    {
        return Ok(ApiError::NotFoundText("Company not found.".into()));
    }
    if !exists("SELECT id FROM `user` WHERE id = ?", user.to_owned()).await? {
        return Ok(ApiError::NotFoundText("User not found.".into()));
    }
    Err(ApiError::Internal(anyhow::anyhow!("problem statement insert failed on a foreign key")))
}

/// `GET …/{id}/`: S.
pub async fn one<const ADMIN: bool>(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user, ADMIN).await?;
    let mut conn = st.core.pool.acquire().await?;
    let row = scope.find(&mut conn, &id).await?;
    let mut shown = rows::page(&st, &mut conn, std::slice::from_ref(&row), Reader::Manager).await?;
    Ok(envelope::ok(&shown.pop().unwrap_or_default()))
}

/// `DELETE …/{id}/`: the row locked, then deleted with its interactions;
/// an audit row records it.
pub async fn remove<const ADMIN: bool>(
    State(st): State<ProjectsState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let scope = Scope::of(&st, &user, ADMIN).await?;
    let mut tx = st.core.pool.begin().await?;
    scope.find(&mut tx, &id).await?;
    let held = lock(&mut tx, &id, scope.owner()).await?.ok_or_else(not_found)?;
    let entry = Entry {
        action: Action::ProblemStatementDelete,
        actor_id: user.id(),
        subject_id: None,
        ig_id: None,
        entity_name: "problem_statement",
        entity_id: &held.id,
        old_data: Some(json!({"title": held.title, "status": held.status, "company_id": held.company_id,
                              "community_id": held.community_id})),
        new_data: None,
        remarks: None,
    };
    audit::record(&mut tx, entry).await?;
    sqlx::query("DELETE FROM problem_statement WHERE id = ?").bind(&held.id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(envelope::ok_message("Problem statement deleted."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_and_search_follow_django_with_any_case() {
        assert_eq!(source(Some("source=Company")), Some("company"));
        assert_eq!(source(Some("source=MULEARN")), Some("mulearn"));
        assert_eq!(source(Some("source=other")), None);
        let (term, args) = search_terms(&["ps.title", "co.name"], "Learn");
        assert_eq!(term, "(ps.title LIKE ? OR co.name LIKE ?)");
        assert_eq!(args.len(), 2);
        let (term, _) = search_terms(&["ps.title", "co.name"], "by MuLearn");
        assert_eq!(term, "((ps.title LIKE ? OR co.name LIKE ?) OR ps.source = 'mulearn')");
    }

    #[test]
    fn the_filter_keeps_the_company_scope_first() {
        let company = Scope::Company(Company { id: "c".into(), name: "C".into(), company_user_id: "u".into() });
        let w = filter(Some("status=draft&category=AI%20%2F%20ML&source=Community&company_id="), &company);
        assert_eq!(w.terms(), ["ps.company_id = ?", "ps.source = ?", "ps.status = ?", "ps.category LIKE ?"]);
        assert_eq!(
            w.args(),
            [Arg::Str("c".into()), Arg::Str("community".into()), Arg::Str("draft".into()), Arg::Str("AI / ML".into())]
        );
        let w = filter(Some("category=50%25&community_id=o"), &Scope::Admin);
        assert_eq!(w.terms(), ["TRUE", "ps.category LIKE ?", "ps.community_id = ?"]);
        assert_eq!(w.args()[0], Arg::Str("50\\%".into()));
    }
}
