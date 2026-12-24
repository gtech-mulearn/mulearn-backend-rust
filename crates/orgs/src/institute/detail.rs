//! One organisation by its code (compared folded, as Django's
//! `filter(code=...)`), for Admins:
//!
//! - `GET institutes/info/{org_code}/` (`InstitutionDetailsAPI`): a list of
//!   at most one row, its ids named `*_uuid`, karma and member count from the
//!   cached columns; an unknown code is `[]`, as on Django.
//! - `GET institutes/prefill/{org_code}/` (`InstitutionPrefillAPI`): the
//!   row's ids as `*_id`. W3-ORG-15: `affiliation_name` is the affiliation's
//!   title (Django read a field that does not exist, so it was always
//!   `null`), and an unknown code is 400 [`UNKNOWN_CODE`] (Django answered
//!   200 with every field blank).
//!
//! Both read one query.

use axum::extract::{Path, State};
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::permission::Permission;
use serde_json::{Value, json};
use sqlx::{FromRow, MySqlPool};

use super::{UNKNOWN_CODE, located};
use crate::OrgsState;

/// An organisation with its affiliation and location chain.
#[derive(Debug, Clone, FromRow)]
pub struct Located {
    id: String,
    title: String,
    code: String,
    affiliation_id: Option<String>,
    affiliation_name: Option<String>,
    district_id: Option<String>,
    district_name: Option<String>,
    zone_id: Option<String>,
    zone_name: Option<String>,
    state_id: Option<String>,
    state_name: Option<String>,
    country_id: Option<String>,
    country_name: Option<String>,
    karma: i32,
    user_count: i32,
}

const SELECT: &str = concat!(
    "SELECT o.id, o.title, o.code, a.id AS affiliation_id, a.title AS affiliation_name, d.id AS district_id,
            d.name AS district_name, z.id AS zone_id, z.name AS zone_name, s.id AS state_id, s.name AS state_name,
            c.id AS country_id, c.name AS country_name, o.cached_total_karma AS karma,
            o.cached_member_count AS user_count ",
    located!(),
    " WHERE o.code = ?"
);

impl Located {
    /// `info/`'s row (Django's `.values(...)` keys, in order).
    pub fn info(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "code": self.code,
            "affiliation_uuid": self.affiliation_id,
            "affiliation_name": self.affiliation_name,
            "district_uuid": self.district_id,
            "district_name": self.district_name,
            "zone_uuid": self.zone_id,
            "zone_name": self.zone_name,
            "state_uuid": self.state_id,
            "state_name": self.state_name,
            "country_uuid": self.country_id,
            "country_name": self.country_name,
            "karma": self.karma,
            "user_count": self.user_count,
        })
    }

    /// `prefill/`'s object (`InstitutionPrefillSerializer` keys, in order).
    pub fn prefill(&self) -> Value {
        json!({
            "id": self.id,
            "title": self.title,
            "code": self.code,
            "affiliation_id": self.affiliation_id,
            "affiliation_name": self.affiliation_name,
            "district_id": self.district_id,
            "district_name": self.district_name,
            "zone_id": self.zone_id,
            "zone_name": self.zone_name,
            "state_id": self.state_id,
            "state_name": self.state_name,
            "country_id": self.country_id,
            "country_name": self.country_name,
        })
    }
}

/// The organisation whose code is `code`; codes are unique (folded).
async fn find(pool: &MySqlPool, code: &str) -> sqlx::Result<Option<Located>> {
    sqlx::query_as(SELECT).bind(code).fetch_optional(pool).await
}

/// `GET institutes/info/{org_code}/`.
pub async fn info(State(st): State<OrgsState>, user: AuthUser, Path(code): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let found = find(&st.core.pool, &code).await?;
    Ok(envelope::ok(&found.iter().map(Located::info).collect::<Vec<_>>()))
}

/// `GET institutes/prefill/{org_code}/`.
pub async fn prefill(State(st): State<OrgsState>, user: AuthUser, Path(code): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgManage).await?;
    let found = find(&st.core.pool, &code).await?.ok_or_else(|| ApiError::bad(UNKNOWN_CODE))?;
    Ok(envelope::ok(&found.prefill()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_shapes_in_djangos_keys() {
        let row = Located {
            id: "o".into(),
            title: "T".into(),
            code: "C".into(),
            affiliation_id: Some("a".into()),
            affiliation_name: Some("KTU".into()),
            district_id: Some("d".into()),
            district_name: Some("Dn".into()),
            zone_id: Some("z".into()),
            zone_name: Some("Zn".into()),
            state_id: Some("s".into()),
            state_name: Some("Sn".into()),
            country_id: None,
            country_name: None,
            karma: 9,
            user_count: 2,
        };
        assert_eq!(
            row.info().to_string(),
            r#"{"id":"o","title":"T","code":"C","affiliation_uuid":"a","affiliation_name":"KTU","district_uuid":"d","district_name":"Dn","zone_uuid":"z","zone_name":"Zn","state_uuid":"s","state_name":"Sn","country_uuid":null,"country_name":null,"karma":9,"user_count":2}"#
        );
        assert_eq!(
            row.prefill().to_string(),
            r#"{"id":"o","title":"T","code":"C","affiliation_id":"a","affiliation_name":"KTU","district_id":"d","district_name":"Dn","zone_id":"z","zone_name":"Zn","state_id":"s","state_name":"Sn","country_id":null,"country_name":null}"#
        );
    }
}
