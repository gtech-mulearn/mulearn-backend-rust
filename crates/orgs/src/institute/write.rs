//! `POST institutes/create/` and `PUT institutes/edit/{org_code}/`
//! (`InstitutionPostUpdateDeleteAPI.post`, `.put`), for Admins.
//!
//! - The body is checked by [`input::read`]; a create's errors are
//!   `general: [{field: [message]}]`, an edit's are spread into `message`, as
//!   Django's. An edit first finds the organisation by code (folded) and
//!   locks it ([`UNKNOWN_CODE`]), then reads the body.
//! - Every College has its `college` row (level 0 when new) and no other type
//!   has one, after a create and after every edit (W3-ORG-9: Django added
//!   the row only for an exact `College`, and on an edit only when the type
//!   changed; it never removed one).
//! - The write and its audit row commit together (W3-ORG-26); an edit that
//!   changes nothing writes no audit row. Two writes of one code at once: the
//!   unique key refuses the second with [`input::CODE_TAKEN`].
//! - After the commit, the signup lists are read again and Discord hears of
//!   a community's create, rename or removal with the saved titles, one
//!   message per edit ([`community_message`]; W3-ORG-19: Django could send
//!   two, and only for an exact `Community`).

use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use chrono::NaiveDateTime;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::form::{Body, Errors};
use platform::permission::Permission;
use platform::time::now_micros;
use sqlx::MySqlConnection;

use super::UNKNOWN_CODE;
use super::input::{self, CODE_TAKEN, Input};
use crate::OrgsState;
use crate::kind::OrgType;
use crate::trail::{self, About};

/// A create done.
pub const CREATED: &str = "Organisation added successfully";
/// An edit done.
pub const EDITED: &str = "Organization edited successfully";

/// The audit rows' table.
pub const ENTITY: &str = "organization";

/// Discord's message about a community after an edit from `old` to `new`
/// (type, title), as `(action, values)`.
///
/// ```
/// use orgs::institute::write::community_message;
/// use orgs::kind::OrgType::{College, Community};
/// assert_eq!(community_message((Some(Community), "A"), (Community, "B")), Some(("edit", vec!["B", "A"])));
/// assert_eq!(community_message((Some(Community), "A"), (College, "B")), Some(("delete", vec!["A"])));
/// assert_eq!(community_message((None, "A"), (Community, "B")), Some(("create", vec!["B"])));
/// assert_eq!(community_message((Some(Community), "A"), (Community, "A")), None);
/// assert_eq!(community_message((Some(College), "A"), (College, "B")), None);
/// ```
pub fn community_message<'a>(
    (old_kind, old_title): (Option<OrgType>, &'a str),
    (new_kind, new_title): (OrgType, &'a str),
) -> Option<(&'static str, Vec<&'a str>)> {
    match (old_kind == Some(OrgType::Community), new_kind == OrgType::Community) {
        (true, true) if old_title != new_title => Some(("edit", vec![new_title, old_title])),
        (true, false) => Some(("delete", vec![old_title])),
        (false, true) => Some(("create", vec![new_title])),
        _ => None,
    }
}

/// A unique-key refusal (two writes of one code at once) as the code's
/// field error, placed by `place`.
fn unique(e: sqlx::Error, place: fn(Errors) -> ApiError) -> ApiError {
    match &e {
        sqlx::Error::Database(d) if d.is_unique_violation() => {
            let mut errors = Errors::default();
            errors.add("code", CODE_TAKEN);
            place(errors)
        }
        _ => e.into(),
    }
}

/// Gives a College its `college` row when it has none; removes it from any
/// other type.
async fn sync_college(
    conn: &mut MySqlConnection,
    org_id: &str,
    kind: OrgType,
    by: &str,
    now: NaiveDateTime,
) -> sqlx::Result<()> {
    if kind == OrgType::College {
        sqlx::query(
            "INSERT INTO college (id, level, org_id, updated_by, updated_at, created_by, created_at)
             SELECT ?, 0, ?, ?, ?, ?, ? FROM DUAL WHERE NOT EXISTS (SELECT 1 FROM college WHERE org_id = ?)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(org_id)
        .bind(by)
        .bind(now)
        .bind(by)
        .bind(now)
        .bind(org_id)
        .execute(conn)
        .await?;
    } else {
        sqlx::query("DELETE FROM college WHERE org_id = ?").bind(org_id).execute(conn).await?;
    }
    Ok(())
}

/// `POST institutes/create/`.
pub async fn create(
    State(st): State<OrgsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let body = Body::parse(&headers, &bytes)?;
    let mut tx = st.core.pool.begin().await?;
    let input = input::read(&mut tx, &body, "").await?.map_err(Errors::into_general_error)?;
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_micros();
    sqlx::query(
        "INSERT INTO organization (id, title, code, org_type, affiliation_id, district_id, updated_by, updated_at,
                                   created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&input.title)
    .bind(&input.code)
    .bind(input.kind.as_str())
    .bind(&input.affiliation)
    .bind(&input.district)
    .bind(user.id())
    .bind(now)
    .bind(user.id())
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(|e| unique(e, Errors::into_general_error))?;
    sync_college(&mut tx, &id, input.kind, user.id(), now).await?;
    let about = About { entity: ENTITY, id: &id, subject: None };
    trail::record(&mut tx, Action::OrgCreate, user.id(), about, None, Some(input.audited())).await?;
    tx.commit().await?;
    st.changed();
    if input.kind == OrgType::Community {
        st.core.webhooks.general_update("community", "create", &[&input.title]);
    }
    Ok(envelope::ok_message(CREATED))
}

/// A stored organisation, as an edit or a delete finds it.
#[derive(Debug, sqlx::FromRow)]
pub(crate) struct Stored {
    /// `id`.
    pub id: String,
    /// `title`.
    pub title: String,
    /// `code`.
    pub code: String,
    /// `org_type`, as stored.
    pub org_type: String,
    /// `affiliation_id`.
    pub affiliation_id: Option<String>,
    /// `district_id`.
    pub district_id: Option<String>,
}

impl Stored {
    /// The audited fields.
    pub fn audited(&self) -> serde_json::Value {
        input::audited(
            &self.title,
            &self.code,
            &self.org_type,
            self.affiliation_id.as_deref(),
            self.district_id.as_deref(),
        )
    }
}

/// The organisation with `code` (compared folded, as Django's filter),
/// locked until the transaction ends.
pub(crate) async fn lock(conn: &mut MySqlConnection, code: &str) -> sqlx::Result<Option<Stored>> {
    sqlx::query_as(
        "SELECT id, title, code, org_type, affiliation_id, district_id FROM organization WHERE code = ? FOR UPDATE",
    )
    .bind(code)
    .fetch_optional(conn)
    .await
}

/// `PUT institutes/edit/{org_code}/`.
pub async fn edit(
    State(st): State<OrgsState>,
    user: AuthUser,
    Path(code): Path<String>,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let mut tx = st.core.pool.begin().await?;
    let old = lock(&mut tx, &code).await?.ok_or_else(|| ApiError::bad(UNKNOWN_CODE))?;
    // Django found the row before it read the body.
    let body = Body::parse(&headers, &bytes)?;
    let new: Input = input::read(&mut tx, &body, &old.id).await?.map_err(Errors::into_message_error)?;
    let now = now_micros();
    sqlx::query(
        "UPDATE organization SET title = ?, code = ?, org_type = ?, affiliation_id = ?, district_id = ?,
                updated_by = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&new.title)
    .bind(&new.code)
    .bind(new.kind.as_str())
    .bind(&new.affiliation)
    .bind(&new.district)
    .bind(user.id())
    .bind(now)
    .bind(&old.id)
    .execute(&mut *tx)
    .await
    .map_err(|e| unique(e, Errors::into_message_error))?;
    sync_college(&mut tx, &old.id, new.kind, user.id(), now).await?;
    let before = old.audited();
    let after = new.audited();
    if before != after {
        let about = About { entity: ENTITY, id: &old.id, subject: None };
        trail::record(&mut tx, Action::OrgUpdate, user.id(), about, Some(before), Some(after)).await?;
    }
    tx.commit().await?;
    st.changed();
    let old_kind = OrgType::parse(&old.org_type);
    if let Some((action, values)) = community_message((old_kind, &old.title), (new.kind, &new.title)) {
        st.core.webhooks.general_update("community", action, &values);
    }
    Ok(envelope::ok_message(EDITED))
}
