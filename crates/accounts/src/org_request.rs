//! `POST organization/create/`: the caller asks for an organisation the
//! lists do not have. The request is a row of `unverified_organization`
//! (`created_by` the caller) that an admin verifies later.
//!
//! The fields are Django's serializer's: `title` (100 characters) and
//! `org_type` (College, Company, Community or School) required,
//! `graduation_year` and `department` optional and nullable; refusals are
//! DRF's field map inside `message.general`. W2-REG-34: a year outside the
//! column's range is a field error (Django: 500), and a user may send ten
//! requests an hour (Django: no limit, each one a row for the admins).

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::form::{Body, CharSpec, Errors, integer_field, primary_key_field};
use platform::throttle::{Limiter, Rate};
use serde_json::Value;

use crate::AccountsState;

/// The organisation types a request may name (`OrganizationType`).
pub const TYPES: [&str; 4] = ["College", "Company", "Community", "School"];

/// The answer to a type outside [`TYPES`] (Django's).
pub const BAD_TYPE: &str = "Invalid organization type";

/// The success message (Django's).
pub const SUBMITTED: &str = "Organization Request Submitted.";

/// Requests per user.
pub const RATE: Rate = Rate::per_hour(10);

/// The per-user limit, `factor` times [`RATE`].
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("register_org_request", RATE.times(factor))
}

/// `field`'s error, when there is one, goes to `errors`.
fn keep<T>(errors: &mut Errors, field: &str, result: Result<T, String>) -> Option<T> {
    result.map_err(|message| errors.add(field, message)).ok()
}

/// `org_type`: a required `CharField(max_length=25)` that must be one of
/// [`TYPES`].
fn org_type(body: &Body) -> Result<Option<String>, String> {
    match body.char("org_type", &CharSpec::text(25), true)? {
        Some(t) if !TYPES.contains(&t.as_str()) => Err(BAD_TYPE.to_owned()),
        t => Ok(t),
    }
}

/// `graduation_year`: an `IntegerField(required=False, allow_null=True)` in
/// the range of the `INT` column. A form's empty value is null, as DRF reads
/// it.
fn graduation_year(body: &Body) -> Result<Option<i64>, String> {
    match body.get("graduation_year") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.is_empty() && body.is_form() => Ok(None),
        Some(v) => integer_field(v, Some(i32::MIN.into()), Some(i32::MAX.into())).map(Some),
    }
}

/// `POST organization/create/`.
pub async fn create(
    State(st): State<AccountsState>,
    user: AuthUser,
    headers: HeaderMap,
    bytes: Bytes,
) -> ApiResult<Response> {
    st.org_requests.check(user.id())?;
    let body = Body::parse_object(&headers, &bytes)?;
    let mut errors = Errors::default();
    let title = keep(&mut errors, "title", body.char("title", &CharSpec::text(100), true));
    let kind = keep(&mut errors, "org_type", org_type(&body));
    let year = keep(&mut errors, "graduation_year", graduation_year(&body));
    let mut tx = st.core.pool.begin().await?;
    let department = match body.get("department") {
        None => Some(None),
        Some(v) => keep(&mut errors, "department", primary_key_field(&mut *tx, "department", v, true).await?),
    };
    let (Some(Some(title)), Some(Some(org_type)), Some(graduation_year), Some(department)) =
        (title, kind, year, department)
    else {
        return Err(errors.into_general_error());
    };
    sqlx::query(
        "INSERT INTO unverified_organization (id, title, org_type, graduation_year, department_id, created_by, created_at)
         VALUES (?, ?, ?, ?, ?, ?, UTC_TIMESTAMP())",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(&title)
    .bind(&org_type)
    .bind(graduation_year)
    .bind(&department)
    .bind(user.id())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(envelope::ok_message(SUBMITTED))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn json(v: Value) -> Body {
        let Value::Object(map) = v else { panic!("an object") };
        Body::from_json(map)
    }

    #[test]
    fn the_type_is_one_of_four() {
        for t in TYPES {
            assert_eq!(org_type(&json(json!({"org_type": t}))), Ok(Some(t.to_owned())));
        }
        assert_eq!(org_type(&json(json!({"org_type": "college"}))), Err(BAD_TYPE.into()), "case counts, as in Django");
        assert_eq!(org_type(&json(json!({"org_type": " School "}))), Ok(Some("School".into())), "trimmed first");
        assert!(org_type(&json(json!({}))).is_err());
        assert_eq!(
            org_type(&json(json!({"org_type": "x".repeat(26)}))).unwrap_err(),
            "Ensure this field has no more than 25 characters."
        );
    }

    #[test]
    fn the_year_fits_the_column() {
        assert_eq!(graduation_year(&json(json!({}))), Ok(None));
        assert_eq!(graduation_year(&json(json!({"graduation_year": null}))), Ok(None));
        assert_eq!(graduation_year(&json(json!({"graduation_year": "2027"}))), Ok(Some(2027)));
        assert_eq!(graduation_year(&json(json!({"graduation_year": 2_147_483_647}))), Ok(Some(2_147_483_647)));
        assert_eq!(
            graduation_year(&json(json!({"graduation_year": 2_147_483_648_i64}))),
            Err("Ensure this value is less than or equal to 2147483647.".into())
        );
        assert!(graduation_year(&json(json!({"graduation_year": -2_147_483_649_i64}))).is_err());
        assert_eq!(graduation_year(&json(json!({"graduation_year": ""}))), Err("A valid integer is required.".into()));
    }
}
