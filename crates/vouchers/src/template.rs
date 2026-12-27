//! `GET base-template/` (`VoucherBaseTemplateAPI`): the import workbook.
//!
//! "Sheet1" holds the seven import headers; "Data Definitions" lists the
//! hashtags, months and weeks a row may name, from row 2. W5-KV-3:
//! `voucher.import` only, live tasks only, sorted by hashtag. W5-KV-6:
//! "Sheet1" is the first and active sheet, the one the import reads.

use axum::extract::State;
use axum::response::Response;
use platform::auth::AuthUser;
use platform::envelope::ApiResult;
use platform::openapi::{FileBytes, Forbidden, ServerError};
use platform::permission::Permission;
use platform::sheet::Sheet;
use serde_json::{Value, json};

use crate::VouchersState;
use crate::form::{MONTHS, WEEKS};
use crate::import::HEADERS;

/// The file's name.
pub const FILE: &str = "voucher_base_template.xlsx";

/// The two sheets for `hashtags`.
///
/// ```
/// let sheets = vouchers::template::sheets(&["#a".into()]);
/// assert_eq!((sheets[0].name, sheets[1].name), ("Sheet1", "Data Definitions"));
/// assert_eq!(sheets[0].rows.len(), 1, "headers only");
/// assert_eq!(sheets[1].rows.len(), 13, "headers and the twelve months");
/// ```
#[must_use]
pub fn sheets(hashtags: &[String]) -> Vec<Sheet<'static>> {
    let headers: Vec<Value> = HEADERS.iter().map(|h| json!(h)).collect();
    let longest = hashtags.len().max(MONTHS.len());
    let mut definitions = vec![vec![json!("hashtag"), json!("month"), json!("week")]];
    for i in 0..longest {
        definitions.push(vec![
            hashtags.get(i).map_or(Value::Null, |h| json!(h)),
            MONTHS.get(i).map_or(Value::Null, |m| json!(m)),
            WEEKS.get(i).map_or(Value::Null, |w| json!(w)),
        ]);
    }
    vec![Sheet { name: "Sheet1", rows: vec![headers] }, Sheet { name: "Data Definitions", rows: definitions }]
}

/// `GET base-template/`: the workbook.
///
/// # Errors
/// 403 without `voucher.import`.
#[utoipa::path(
    get,
    path = "/base-template/",
    operation_id = "vouchers.template",
    tag = "vouchers",
    summary = "Download the import workbook",
    description = "`voucher_base_template.xlsx`: \"Sheet1\" holds the import's headers; \"Data Definitions\" lists \
        the hashtags of live tasks, the months and the weeks a row may name.",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "The workbook.", content_type = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            body = FileBytes, headers(
            ("Content-Disposition" = String, description = "`attachment; filename=\"voucher_base_template.xlsx\"`"),
        )),
        (status = 403, response = Forbidden),
        (status = "5XX", response = ServerError),
    )
)]
pub async fn download(State(st): State<VouchersState>, user: AuthUser) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::VoucherImport).await?;
    let hashtags: Vec<String> =
        sqlx::query_scalar("SELECT hashtag FROM task_list WHERE is_deleted = 0 ORDER BY hashtag, id")
            .fetch_all(&st.core.pool)
            .await?;
    interns::sheet::download(FILE, &sheets(&hashtags))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_list_hashtags_months_and_weeks_from_row_two() {
        let tags: Vec<String> = (0..14).map(|i| format!("#t{i:02}")).collect();
        let s = sheets(&tags);
        assert_eq!(s[0].rows[0], HEADERS.iter().map(|h| json!(h)).collect::<Vec<_>>());
        let d = &s[1].rows;
        assert_eq!(d.len(), 15);
        assert_eq!(d[1], vec![json!("#t00"), json!("January"), json!("W1")]);
        assert_eq!(d[12], vec![json!("#t11"), json!("December"), Value::Null]);
        assert_eq!(d[14], vec![json!("#t13"), Value::Null, Value::Null]);
    }
}
