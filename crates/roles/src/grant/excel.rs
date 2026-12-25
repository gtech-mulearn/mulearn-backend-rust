//! `POST dashboard/roles/bulk-assign-excel/` (`UserRoleBulkAssignAPI`) and
//! `GET dashboard/roles/base-template/` (`RoleBaseTemplateAPI`).
//!
//! The workbook under `user_roles_list` is read within
//! [`interns::sheet`]'s limits (W3-ROL-11); its header row names `muid` and
//! `role`, and optionally `team`, `join_date` and `end_date`. Every row is
//! checked and each refused one is listed with its reason. The people,
//! roles and teams are read in one query each.
//!
//! - Intern and Intern Lead rows go through
//!   [`interns::membership::import`], one transaction per row.
//! - A Mentor row makes the person a mentor of the general `MENTOR` tier
//!   through the mentors crate (D-Q2), one transaction per row.
//! - `Admins` rows are refused (D-Q4), and Company rows too: a company
//!   needs a name and a description the sheet does not carry (W3-ROL-9).
//! - Every other row is a plain link. Those rows are written together: the
//!   users locked in id order, the links checked again under the lock, one
//!   insert and one audit insert (W3-ROL-11, W3-ROL-13).
//!
//! The answer keeps `Success` and `Failed` and adds `success_count`,
//! `error_count` and `errors` (`{muid, role, error}`), which the dashboard
//! reads (D-Q6).

use std::collections::{HashMap, HashSet};

use axum::extract::multipart::MultipartRejection;
use axum::extract::{Multipart, State};
use axum::response::Response;
use interns::membership::{self, ActorRole, By, Changed, Error};
use interns::sheet::{self, Row};
use platform::auth::AuthUser;
use platform::envelope::{ApiError, ApiResult, Message, ok_with};
use platform::permission::{Permission, role};
use platform::sheet::Sheet;
use platform::sql::{fetch_in, repeat_row};
use platform::time::now_micros;
use serde_json::{Value, json};
use users::verification::write::OWN;

use super::mentor::{self, Request};
use super::{audit_grant, bulk_refusal, entry, lock_active};
use crate::RolesState;
use crate::bulk::same_user;

/// The upload's multipart field.
pub const FIELD: &str = "user_roles_list";
/// The template's file name.
pub const FILE_NAME: &str = "role_base_template.xlsx";
/// The refusal of a file that is not a workbook.
pub const UNREADABLE: &str = "Could not read the uploaded file. Please ensure it is a valid .xlsx file.";

/// The header row's columns (the last of each name, as Django's row dicts
/// keep it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns {
    muid: usize,
    role: usize,
    team: Option<usize>,
    join: Option<usize>,
    end: Option<usize>,
}

/// The columns, or the refusal naming the first missing one.
///
/// ```
/// use roles::grant::excel::columns;
/// use serde_json::json;
/// assert!(columns(&[json!("role"), json!(" muid ")]).is_ok());
/// assert_eq!(columns(&[json!("role")]).unwrap_err(), "muid does not exist in the file.");
/// assert_eq!(columns(&[json!("muid"), json!("Role")]).unwrap_err(), "role does not exist in the file.");
/// ```
///
/// # Errors
/// Django's text.
pub fn columns(header: &[Value]) -> Result<Columns, String> {
    let names: Vec<String> = header.iter().map(sheet::text).collect();
    let at = |name: &str| names.iter().rposition(|n| n == name);
    let need = |name: &str| at(name).ok_or_else(|| format!("{name} does not exist in the file."));
    Ok(Columns {
        muid: need("muid")?,
        role: need("role")?,
        team: at("team"),
        join: at("join_date"),
        end: at("end_date"),
    })
}

fn cell(row: &[Value], at: Option<usize>) -> &Value {
    at.and_then(|i| row.get(i)).unwrap_or(&Value::Null)
}

/// The answer being built.
#[derive(Debug, Default)]
struct Answer {
    success: Vec<Value>,
    failed: Vec<Value>,
    errors: Vec<Value>,
}

impl Answer {
    fn fail(&mut self, mut row: serde_json::Map<String, Value>, error: impl Into<String>) {
        let error = error.into();
        self.errors.push(json!({"muid": row.get("muid"), "role": row.get("role"), "error": error}));
        row.insert("error".into(), Value::String(error));
        self.failed.push(Value::Object(row));
    }

    fn fail_plain(&mut self, muid: &str, title: &str, error: impl Into<String>) {
        let row = json!({"muid": muid, "role": title});
        self.fail(row.as_object().cloned().unwrap_or_default(), error);
    }
}

/// A row that becomes a plain link.
struct Plain {
    user_id: String,
    full_name: String,
    muid: String,
    role_id: String,
    title: String,
}

/// The sheet's people by lower-case μID and roles by exact title.
type Lookups = (HashMap<String, (String, String)>, HashMap<String, String>, HashMap<String, String>);

async fn lookups(st: &RolesState, data: &[Row], cols: Columns) -> sqlx::Result<Lookups> {
    let pick = |at: usize| -> Vec<String> {
        let set: HashSet<String> =
            data.iter().map(|(_, r)| sheet::text(cell(r, Some(at)))).filter(|t| !t.is_empty()).collect();
        set.into_iter().collect()
    };
    let sql = concat!(
        "SELECT u.id, u.muid, u.full_name FROM `user` u WHERE u.muid IN ({ids}) AND ",
        platform::active_user!()
    );
    let people: Vec<(String, String, String)> = fetch_in(&st.core.pool, sql, &[], &pick(cols.muid)).await?;
    let roles: Vec<(String, String)> =
        fetch_in(&st.core.pool, "SELECT id, title FROM role WHERE title IN ({ids})", &[], &pick(cols.role)).await?;
    let teams: Vec<(String, String)> =
        sqlx::query_as("SELECT id, code FROM intern_teams WHERE is_active = 1 ORDER BY id")
            .fetch_all(&st.core.pool)
            .await?;
    Ok((
        people.into_iter().map(|(id, muid, name)| (muid.to_lowercase(), (id, name))).collect(),
        roles.into_iter().map(|(id, title)| (title, id)).collect(),
        teams.into_iter().map(|(id, code)| (code.to_uppercase(), id)).collect(),
    ))
}

/// `POST bulk-assign-excel/`.
pub async fn import(
    State(st): State<RolesState>,
    user: AuthUser,
    form: Result<Multipart, MultipartRejection>,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let file = sheet::upload(form, FIELD).await.map_err(|e| ApiError::bad(e.message(UNREADABLE)))?;
    let file = file.ok_or_else(|| ApiError::bad("File not found."))?;
    let rows = sheet::rows(&file.bytes).map_err(|e| ApiError::bad(e.message(UNREADABLE)))?;
    let Some(((first, header), rest)) = rows.split_first() else { return Err(ApiError::bad("Empty csv file.")) };
    let (header, data): (&[Value], &[Row]) = if *first == 1 { (header, rest) } else { (&[], &rows) };
    let cols = columns(header).map_err(ApiError::bad)?;
    let (people, roles, teams) = lookups(&st, data, cols).await?;
    let mut answer = Answer::default();
    let mut seen = HashSet::new();
    let mut plain = Vec::new();
    let (mut member, mut mentored) = (Changed::default(), mentors::links::Changed::default());
    let by = By { actor: user.id(), role: ActorRole::Admin, now: now_micros() };
    for (_, row) in data {
        let (muid, title) = (sheet::text(cell(row, Some(cols.muid))), sheet::text(cell(row, Some(cols.role))));
        let code = sheet::text(cell(row, cols.team));
        let blank = |at: Option<usize>| sheet::text(cell(row, at)).is_empty();
        if muid.is_empty() && title.is_empty() && code.is_empty() && blank(cols.join) && blank(cols.end) {
            continue;
        }
        if !seen.insert((muid.to_lowercase(), title.clone())) {
            let mut kept = serde_json::Map::new();
            kept.insert("muid".into(), json!(muid));
            kept.insert("role".into(), json!(title));
            for (key, at) in [("team", cols.team), ("join_date", cols.join), ("end_date", cols.end)] {
                if at.is_some() {
                    kept.insert(key.into(), cell(row, at).clone());
                }
            }
            answer.fail(kept, "Duplicate entry");
            continue;
        }
        let person = people.get(&muid.to_lowercase());
        let error = match (person, roles.get(&title)) {
            (Some((id, _)), _) if same_user(id, user.id()) => Some(OWN.to_owned()),
            (None, _) => Some(format!("Invalid user muid: {muid}")),
            (_, None) => Some(format!("Invalid role: {title}")),
            _ if title != role::MENTOR => bulk_refusal(&title),
            _ => None,
        };
        if let Some(error) = error {
            answer.fail_plain(&muid, &title, error);
            continue;
        }
        let (Some((uid, full_name)), Some(role_id)) = (person, roles.get(&title)) else { continue };
        if title == role::INTERN || title == role::INTERN_LEAD {
            let team = teams.get(&code.to_uppercase());
            let dates = (
                sheet::date(cell(row, cols.join)).and_then(Result::ok),
                sheet::date(cell(row, cols.end)).and_then(Result::ok),
            );
            let error = match team {
                _ if code.is_empty() => Some("team is required for the Intern and Intern Lead roles.".to_owned()),
                None => Some(format!("No team with code '{code}'.")),
                Some(team) => {
                    match one_member(&st, &by, (uid, team, title == role::INTERN_LEAD), (role_id, &title), dates).await
                    {
                        Ok(c) => {
                            member.merge(c);
                            answer.success.push(json!({"user": uid, "role": role_id}));
                            None
                        }
                        Err(Error::Refused(text)) => Some(text),
                        Err(Error::Db(_)) => Some("Unexpected error.".to_owned()),
                    }
                }
            };
            if let Some(error) = error {
                let row = json!({"muid": muid, "role": title, "team": code});
                answer.fail(row.as_object().cloned().unwrap_or_default(), error);
            }
        } else if title == role::MENTOR {
            match one_mentor(&st, user.id(), (uid, &muid), (role_id, &title)).await {
                Ok(Ok(c)) => {
                    mentored.merge(c);
                    answer.success.push(json!({"user": full_name, "role": title}));
                }
                Ok(Err(text)) => answer.fail_plain(&muid, &title, text),
                Err(_) => answer.fail_plain(&muid, &title, "Unexpected error."),
            }
        } else {
            let p = Plain { user_id: uid.clone(), full_name: full_name.clone(), muid, role_id: role_id.clone(), title };
            plain.push(p);
        }
    }
    write_plain(&st, user.id(), plain, &mut answer).await?;
    member.sync(&st.core).await;
    mentored.sync(&st.core).await;
    let body = json!({
        "Success": answer.success,
        "Failed": answer.failed,
        "success_count": answer.success.len(),
        "error_count": answer.errors.len(),
        "errors": answer.errors,
    });
    Ok(ok_with(&Message::default(), &body))
}

/// One Intern or Intern Lead row in its own transaction.
async fn one_member(
    st: &RolesState,
    by: &By<'_>,
    (uid, team, lead): (&str, &str, bool),
    role: (&str, &str),
    dates: (Option<chrono::NaiveDate>, Option<chrono::NaiveDate>),
) -> Result<Changed, Error> {
    let mut tx = st.core.pool.begin().await?;
    let (_, changed) = membership::import(&mut tx, by, uid, team, lead, dates).await?;
    audit_grant(&mut tx, by.actor, uid, role).await?;
    tx.commit().await?;
    Ok(changed)
}

/// One Mentor row in its own transaction, or the row's refusal.
async fn one_mentor(
    st: &RolesState,
    actor: &str,
    (uid, muid): (&str, &str),
    (role_id, title): (&str, &str),
) -> sqlx::Result<Result<mentors::links::Changed, String>> {
    let mut tx = st.core.pool.begin().await?;
    let Some(uid) = lock_active(&mut tx, uid).await? else { return Ok(Err(super::NO_USER.to_owned())) };
    let held: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM user_role_link WHERE user_id = ? AND role_id = ?)")
            .bind(&uid)
            .bind(role_id)
            .fetch_one(&mut *tx)
            .await?;
    if held {
        return Ok(Err(format!("User {muid} already has role {title}")));
    }
    let (_, changed) = match mentor::provision(&mut tx, &uid, actor, &Request::plain()).await? {
        Ok(done) => done,
        Err(e) => return Ok(Err(first_message(&e))),
    };
    audit_grant(&mut tx, actor, &uid, (role_id, title)).await?;
    tx.commit().await?;
    Ok(Ok(changed))
}

/// The first message of field errors.
fn first_message(e: &platform::form::Errors) -> String {
    e.0.values()
        .find_map(|v| v.as_array().and_then(|a| a.first()).and_then(Value::as_str))
        .unwrap_or_default()
        .to_owned()
}

/// The plain rows together: locked, checked again, one insert.
async fn write_plain(st: &RolesState, actor: &str, rows: Vec<Plain>, answer: &mut Answer) -> ApiResult<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let mut tx = st.core.pool.begin().await?;
    let users: Vec<&str> = rows.iter().map(|r| r.user_id.as_str()).collect();
    platform::db::lock_users(&mut tx, &users).await?;
    let held: Vec<(String, String)> =
        fetch_in(&mut *tx, "SELECT user_id, role_id FROM user_role_link WHERE user_id IN ({ids})", &[], &users).await?;
    let held: HashSet<(String, String)> = held.into_iter().map(|(u, r)| (u.to_lowercase(), r.to_lowercase())).collect();
    let (given, taken): (Vec<Plain>, Vec<Plain>) =
        rows.into_iter().partition(|r| !held.contains(&(r.user_id.to_lowercase(), r.role_id.to_lowercase())));
    for r in taken {
        answer.fail_plain(&r.muid, &r.title, format!("User {} already has role {}", r.muid, r.title));
    }
    if given.is_empty() {
        return Ok(());
    }
    let links: Vec<String> = given.iter().map(|_| uuid::Uuid::new_v4().to_string()).collect();
    let sql = format!(
        "INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active, is_primary) VALUES {}",
        repeat_row("(?, ?, ?, 1, ?, ?, 1, 0)", given.len())
    );
    let now = now_micros();
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql));
    for (link, r) in links.iter().zip(&given) {
        q = q.bind(link).bind(&r.user_id).bind(&r.role_id).bind(actor).bind(now);
    }
    q.execute(&mut *tx).await?;
    let entries =
        links.iter().zip(&given).map(|(l, r)| entry(true, actor, &r.user_id, (&r.role_id, &r.title), (l, true)));
    platform::audit::record_many(&mut tx, entries.collect()).await?;
    tx.commit().await?;
    let ids: Vec<&str> = given.iter().map(|r| r.user_id.as_str()).collect();
    st.core.permissions.invalidate_many(&ids).await;
    let mut by_title: Vec<(&str, Vec<&str>)> = Vec::new();
    for r in &given {
        answer.success.push(json!({"user": r.full_name, "role": r.title}));
        match by_title.iter_mut().find(|(t, _)| *t == r.title) {
            Some((_, users)) => users.push(&r.user_id),
            None => by_title.push((&r.title, vec![&r.user_id])),
        }
    }
    for (title, users) in by_title {
        st.core.webhooks.bulk_role("update", title, &users);
    }
    Ok(())
}

/// `GET base-template/`: the headers, then every role title and the active
/// teams' codes on "Data Definitions".
pub async fn template(State(st): State<RolesState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::RoleManage).await?;
    let titles: Vec<String> =
        sqlx::query_scalar("SELECT title FROM role ORDER BY title, id").fetch_all(&st.core.pool).await?;
    let codes: Vec<String> = sqlx::query_scalar("SELECT code FROM intern_teams WHERE is_active = 1 ORDER BY code, id")
        .fetch_all(&st.core.pool)
        .await?;
    let mut defs = vec![vec![json!("role"), json!("team")]];
    for i in 0..titles.len().max(codes.len()) {
        defs.push(vec![
            titles.get(i).map_or(Value::Null, |t| json!(t)),
            codes.get(i).map_or(Value::Null, |c| json!(c)),
        ]);
    }
    let headers = ["muid", "role", "team", "join_date", "end_date"].map(Value::from).to_vec();
    sheet::download(
        FILE_NAME,
        &[Sheet { name: "Sheet1", rows: vec![headers] }, Sheet { name: "Data Definitions", rows: defs }],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_row_is_listed_twice() {
        let mut a = Answer::default();
        a.fail_plain("m", "Student", "nope");
        assert_eq!(a.failed, vec![json!({"muid": "m", "role": "Student", "error": "nope"})]);
        assert_eq!(a.errors, vec![json!({"muid": "m", "role": "Student", "error": "nope"})]);
        let mut e = platform::form::Errors::default();
        assert_eq!(first_message(&e), "");
        e.add("a", "x");
        e.add("a", "y");
        e.add("b", "z");
        assert_eq!(first_message(&e), "x");
    }
}
