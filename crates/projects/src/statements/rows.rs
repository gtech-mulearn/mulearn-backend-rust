//! `ProblemStatementSerializer` (**S**): the row every statement route
//! reads, and its two shapes. The page's counts, the caller's own
//! interactions and the mentioned users' pictures are each one lookup for
//! the whole page.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use platform::media::Picture;
use platform::sql::{Arg, IDS, fetch_in};
use platform::time::drf_datetime;
use serde_json::{Map, Value, json};
use sqlx::MySqlConnection;

use super::{INTERACTION_STATUSES, PUBLISHED};
use crate::ProjectsState;

/// The joins every statement read uses (`select_related("company",
/// "community", "on_behalf_of")`).
pub const FROM: &str = "FROM problem_statement ps LEFT JOIN company co ON co.id = ps.company_id
    LEFT JOIN organization org ON org.id = ps.community_id LEFT JOIN `user` ob ON ob.id = ps.on_behalf_of";

/// The columns of [`Row`].
const COLUMNS: &str = "SELECT ps.id, ps.title, ps.description, ps.category, CAST(ps.skills AS CHAR) AS skills,
    ps.deadline, CAST(ps.status AS CHAR) AS status, CAST(ps.source AS CHAR) AS source, ps.company_id,
    co.id AS co_id, co.name AS company_name, co.logo AS company_logo, ps.community_id, org.id AS org_id,
    org.title AS community_title, ob.id AS ob_id, ob.muid AS ob_muid, ob.full_name AS ob_name, ps.created_by,
    ps.created_at, ps.updated_by, ps.updated_at, ps.published_by, ps.published_at ";

/// `SELECT … FROM …` of a statement page.
pub fn select() -> String {
    format!("{COLUMNS}{FROM}")
}

/// One statement with what its shape names.
#[derive(Debug, Clone, sqlx::FromRow)]
#[allow(missing_docs)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub description: String,
    pub category: String,
    pub skills: String,
    pub deadline: Option<NaiveDateTime>,
    pub status: String,
    pub source: String,
    pub company_id: Option<String>,
    pub co_id: Option<String>,
    pub company_name: Option<String>,
    pub company_logo: Option<String>,
    pub community_id: Option<String>,
    pub org_id: Option<String>,
    pub community_title: Option<String>,
    pub ob_id: Option<String>,
    pub ob_muid: Option<String>,
    pub ob_name: Option<String>,
    pub created_by: String,
    pub created_at: NaiveDateTime,
    pub updated_by: String,
    pub updated_at: NaiveDateTime,
    pub published_by: Option<String>,
    pub published_at: Option<NaiveDateTime>,
}

impl Row {
    fn has_company(&self) -> bool {
        self.source == "company" && self.co_id.is_some()
    }

    fn has_community(&self) -> bool {
        self.source == "community" && self.org_id.is_some()
    }

    /// The creator shown is the mentioned user (`creator.type == "user"`).
    fn shows_user(&self) -> bool {
        !self.has_company() && !self.has_community() && self.ob_id.is_some()
    }
}

/// Which of the serializer's two field sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    /// The manage views (`show_audit`): audit ids and `on_behalf_of`.
    Manage,
    /// The learner views: `my_interaction` (the caller's status per
    /// statement id; empty when anonymous).
    Learner(HashMap<String, String>),
}

/// `get_company`: communities and muLearn fill the same slot.
pub fn company(row: &Row) -> Value {
    if row.has_community() {
        return json!({"id": row.community_id, "name": row.community_title, "logo": null});
    }
    if !row.has_company() {
        return json!({"id": null, "name": "muLearn", "logo": null});
    }
    json!({"id": row.company_id, "name": row.company_name, "logo": row.company_logo})
}

/// `get_creator`; `picture` is the mentioned user's `profile_pic`.
pub fn creator(row: &Row, picture: Option<&str>) -> Value {
    if row.has_company() {
        return json!({"type": "company", "id": row.company_id, "name": row.company_name, "logo": row.company_logo});
    }
    if row.has_community() {
        return json!({"type": "community", "id": row.community_id, "name": row.community_title, "logo": null});
    }
    if row.ob_id.is_some() {
        return json!({"type": "user", "id": row.ob_id, "name": row.ob_name, "muid": row.ob_muid, "profile_pic": picture});
    }
    json!({"type": "mulearn", "id": null, "name": "muLearn", "logo": null})
}

/// `get_is_open`: published, with no deadline or one still ahead.
pub fn is_open(status: &str, deadline: Option<NaiveDateTime>, now: NaiveDateTime) -> bool {
    status == PUBLISHED && deadline.is_none_or(|d| d > now)
}

/// `{Trying, Submitted}` from a statement's counts.
pub fn counts_object(counts: Option<&HashMap<String, i64>>) -> Value {
    let mut out = Map::new();
    for status in INTERACTION_STATUSES {
        out.insert(status.to_owned(), json!(counts.and_then(|c| c.get(status)).copied().unwrap_or(0)));
    }
    Value::Object(out)
}

fn time(t: Option<NaiveDateTime>) -> Value {
    t.map_or(Value::Null, |t| Value::String(drf_datetime(t)))
}

/// One statement in `view`'s shape.
pub fn render(
    row: &Row,
    counts: Option<&HashMap<String, i64>>,
    view: &View,
    picture: Option<&str>,
    now: NaiveDateTime,
) -> Value {
    let manage = *view == View::Manage;
    let mut out = Map::new();
    out.insert("id".into(), json!(row.id));
    out.insert("title".into(), json!(row.title));
    out.insert("description".into(), json!(row.description));
    out.insert("category".into(), json!(row.category));
    out.insert("skills".into(), serde_json::from_str(&row.skills).unwrap_or_default());
    out.insert("deadline".into(), time(row.deadline));
    out.insert("status".into(), json!(row.status));
    out.insert("source".into(), json!(row.source));
    out.insert("company".into(), company(row));
    out.insert("creator".into(), creator(row, picture));
    if manage {
        let on_behalf = row.ob_id.as_ref().map(|id| json!({"id": id, "muid": row.ob_muid, "full_name": row.ob_name}));
        out.insert("on_behalf_of".into(), on_behalf.unwrap_or(Value::Null));
    }
    out.insert("is_open".into(), json!(is_open(&row.status, row.deadline, now)));
    out.insert("interaction_counts".into(), counts_object(counts));
    if let View::Learner(mine) = view {
        out.insert("my_interaction".into(), json!(mine.get(&row.id)));
    }
    if manage {
        out.insert("created_by".into(), json!(row.created_by));
    }
    out.insert("created_at".into(), time(Some(row.created_at)));
    if manage {
        out.insert("updated_by".into(), json!(row.updated_by));
    }
    out.insert("updated_at".into(), time(Some(row.updated_at)));
    if manage {
        out.insert("published_by".into(), json!(row.published_by));
    }
    out.insert("published_at".into(), time(row.published_at));
    Value::Object(out)
}

/// `interaction_counts`: `{statement id: {status: n}}` in one query.
///
/// # Errors
/// A database error.
pub async fn counts(conn: &mut MySqlConnection, ids: &[String]) -> sqlx::Result<HashMap<String, HashMap<String, i64>>> {
    let sql = format!(
        "SELECT problem_statement_id, CAST(status AS CHAR), COUNT(*) FROM problem_statement_interaction
          WHERE problem_statement_id IN ({IDS}) GROUP BY problem_statement_id, status"
    );
    let found: Vec<(String, String, i64)> = fetch_in(conn, &sql, &[], ids).await?;
    let mut out: HashMap<String, HashMap<String, i64>> = HashMap::new();
    for (id, status, n) in found {
        out.entry(id).or_default().insert(status, n);
    }
    Ok(out)
}

/// `counts_for`: one statement's `{Trying, Submitted}`.
///
/// # Errors
/// A database error.
pub async fn counts_for(conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Value> {
    let all = counts(conn, &[id.to_owned()]).await?;
    Ok(counts_object(all.get(id)))
}

/// `my_interactions`: the caller's status per statement.
async fn mine(conn: &mut MySqlConnection, user: &str, ids: &[String]) -> sqlx::Result<HashMap<String, String>> {
    let sql = format!(
        "SELECT problem_statement_id, CAST(status AS CHAR) FROM problem_statement_interaction
          WHERE user_id = ? AND problem_statement_id IN ({IDS})"
    );
    let found: Vec<(String, String)> = fetch_in(conn, &sql, &[Arg::Str(user.to_owned())], ids).await?;
    Ok(found.into_iter().collect())
}

/// Who reads a page.
#[derive(Debug, Clone, Copy)]
pub enum Reader<'a> {
    /// A company or an Admin: the manage shape.
    Manager,
    /// A learner, signed in or not: the learner shape.
    Learner(Option<&'a str>),
}

/// A page of statements in the shape `reader` gets.
///
/// # Errors
/// A database error.
pub async fn page(
    st: &ProjectsState,
    conn: &mut MySqlConnection,
    rows: &[Row],
    reader: Reader<'_>,
) -> sqlx::Result<Vec<Value>> {
    let ids: Vec<String> = rows.iter().map(|r| r.id.clone()).collect();
    let counts = counts(conn, &ids).await?;
    let view = match reader {
        Reader::Manager => View::Manage,
        Reader::Learner(Some(user)) => View::Learner(mine(conn, user, &ids).await?),
        Reader::Learner(None) => View::Learner(HashMap::new()),
    };
    let users: Vec<String> = rows.iter().filter(|r| r.shows_user()).filter_map(|r| r.ob_id.clone()).collect();
    let mut pictures = st.core.media.urls(Picture::Profile, users).await.into_iter();
    let now = chrono::Utc::now().naive_utc();
    Ok(rows
        .iter()
        .map(|r| {
            let picture = if r.shows_user() { pictures.next().flatten() } else { None };
            render(r, counts.get(&r.id), &view, picture.as_deref(), now)
        })
        .collect())
}

/// One statement by id with [`select`]'s columns, if it exists.
///
/// # Errors
/// A database error.
pub async fn fetch(conn: &mut MySqlConnection, id: &str, filter: &str, args: &[Arg]) -> sqlx::Result<Option<Row>> {
    let sql = format!("{} WHERE ps.id = ? AND {filter}", select());
    let q = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id);
    platform::bind_args!(q, args).fetch_optional(conn).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 25).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }

    fn row(source: &str) -> Row {
        Row {
            id: "s".into(),
            title: "T".into(),
            description: "D".into(),
            category: "C".into(),
            skills: r#"["Rust"]"#.into(),
            deadline: None,
            status: PUBLISHED.into(),
            source: source.into(),
            company_id: Some("c".into()),
            co_id: Some("c".into()),
            company_name: Some("Acme".into()),
            company_logo: Some("logo.png".into()),
            community_id: Some("o".into()),
            org_id: Some("o".into()),
            community_title: Some("Club".into()),
            ob_id: Some("u".into()),
            ob_muid: Some("u@mulearn".into()),
            ob_name: Some("U".into()),
            created_by: "a".into(),
            created_at: at(1),
            updated_by: "a".into(),
            updated_at: at(2),
            published_by: None,
            published_at: Some(at(3)),
        }
    }

    #[test]
    fn company_and_creator_follow_the_source_and_the_joined_rows() {
        let co = row("company");
        assert_eq!(company(&co), json!({"id": "c", "name": "Acme", "logo": "logo.png"}));
        assert_eq!(creator(&co, None)["type"], "company");
        let club = row("community");
        assert_eq!(company(&club), json!({"id": "o", "name": "Club", "logo": null}));
        assert_eq!(creator(&club, None), json!({"type": "community", "id": "o", "name": "Club", "logo": null}));
        let mut gone = row("company");
        gone.co_id = None;
        assert_eq!(company(&gone), json!({"id": null, "name": "muLearn", "logo": null}));
        assert_eq!(creator(&gone, Some("p"))["type"], "user");
        assert!(gone.shows_user());
        gone.ob_id = None;
        assert_eq!(creator(&gone, None), json!({"type": "mulearn", "id": null, "name": "muLearn", "logo": null}));
        let mu = row("mulearn");
        assert_eq!(
            creator(&mu, Some("p")),
            json!({"type": "user", "id": "u", "name": "U", "muid": "u@mulearn", "profile_pic": "p"})
        );
    }

    #[test]
    fn the_two_views_keep_django_keys_in_order() {
        let r = row("mulearn");
        let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        let manage = render(&r, None, &View::Manage, None, at(0));
        assert_eq!(
            keys(&manage),
            [
                "id",
                "title",
                "description",
                "category",
                "skills",
                "deadline",
                "status",
                "source",
                "company",
                "creator",
                "on_behalf_of",
                "is_open",
                "interaction_counts",
                "created_by",
                "created_at",
                "updated_by",
                "updated_at",
                "published_by",
                "published_at"
            ]
        );
        assert_eq!(manage["on_behalf_of"], json!({"id": "u", "muid": "u@mulearn", "full_name": "U"}));
        assert_eq!(manage["interaction_counts"], json!({"Trying": 0, "Submitted": 0}));
        assert_eq!(manage["skills"], json!(["Rust"]));
        let mine = HashMap::from([("s".to_owned(), "Trying".to_owned())]);
        let counts = HashMap::from([("Submitted".to_owned(), 2)]);
        let learner = render(&r, Some(&counts), &View::Learner(mine), None, at(0));
        assert_eq!(
            keys(&learner),
            [
                "id",
                "title",
                "description",
                "category",
                "skills",
                "deadline",
                "status",
                "source",
                "company",
                "creator",
                "is_open",
                "interaction_counts",
                "my_interaction",
                "created_at",
                "updated_at",
                "published_at"
            ]
        );
        assert_eq!(learner["my_interaction"], "Trying");
        assert_eq!(learner["interaction_counts"], json!({"Trying": 0, "Submitted": 2}));
        assert_eq!(learner["published_at"], "2026-12-25T03:00:00Z");
        assert_eq!(render(&r, None, &View::Learner(HashMap::new()), None, at(0))["my_interaction"], Value::Null);
    }

    #[test]
    fn open_means_published_and_before_the_deadline() {
        assert!(is_open(PUBLISHED, None, at(5)));
        assert!(is_open(PUBLISHED, Some(at(6)), at(5)));
        assert!(!is_open(PUBLISHED, Some(at(5)), at(5)));
        assert!(!is_open("Draft", None, at(5)));
    }
}
