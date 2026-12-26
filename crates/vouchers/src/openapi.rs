//! The vouchers' OpenAPI description (`docs/engineering/openapi.md`): the
//! request bodies and import answer below, the [`crate::rows::Voucher`]
//! every route shows, and the operations on each handler. Paths are
//! relative to [`crate::PREFIX`]; the server nests them there.
//!
//! The bodies here only describe what [`crate::form`] and
//! [`crate::import`] read and write; the API tests check real answers
//! against them.

#![allow(dead_code)] // the fields are read by the schema derive only

use platform::openapi::FileBytes;
use serde::Serialize;
use utoipa::{OpenApi, ToSchema};

use crate::rows::Voucher;

/// A month a voucher may name (`ALLOWED_MONTHS`), exactly as written.
#[derive(Serialize, ToSchema)]
#[allow(missing_docs)] // each name is its own documentation
pub enum Month {
    January,
    February,
    March,
    April,
    May,
    June,
    July,
    August,
    September,
    October,
    November,
    December,
}

/// A week a voucher may name (`ALLOWED_WEEKS`).
#[derive(Serialize, ToSchema)]
#[allow(missing_docs)] // each name is its own documentation
pub enum Week {
    W1,
    W2,
    W3,
    W4,
    W5,
}

/// `POST create/`'s body (`VoucherLogCreateSerializer`); every field is
/// required.
#[derive(ToSchema)]
pub struct CreateVoucher {
    /// The holder's muid or email address; an active account other than the caller.
    user: String,
    /// The hashtag of a task that is not deleted.
    task: String,
    /// The karma to pay on claim, 1 to 2,147,483,647.
    #[schema(minimum = 1, maximum = 2_147_483_647)]
    karma: i64,
    /// The month the karma counts for.
    month: Month,
    /// The week the karma counts for.
    week: Week,
}

/// `PATCH update/{id}/`'s body (`VoucherLogUpdateSerializer`): only the
/// fields to change.
#[derive(ToSchema)]
pub struct EditVoucher {
    /// The new holder's muid or email address; not the caller.
    new_user: Option<String>,
    /// The hashtag of the new task.
    hashtag: Option<String>,
    /// The new karma, 1 to 2,147,483,647.
    #[schema(minimum = 1, maximum = 2_147_483_647)]
    new_karma: Option<i64>,
    /// The new month.
    new_month: Option<Month>,
    /// The new week.
    new_week: Option<Week>,
}

/// `POST import/`'s multipart body.
#[derive(ToSchema)]
pub struct ImportForm {
    /// An `.xlsx` workbook of at most 5 MiB and 1,000 rows under the headers
    /// muid, karma, hashtag, month, week, description and event (the
    /// `base-template/` file).
    voucher_log: FileBytes,
}

/// A voucher an import issued.
#[derive(Serialize, ToSchema)]
pub struct Issued {
    /// The holder's muid.
    muid: String,
    /// The new voucher's claim code.
    code: String,
    /// The holder's full name.
    user: String,
    /// The task's hashtag.
    task: String,
    /// The karma.
    karma: i32,
    /// The month.
    month: String,
    /// The week.
    #[schema(required = true)]
    week: Option<String>,
    /// The row's description.
    #[schema(required = true)]
    description: Option<String>,
    /// The row's event.
    #[schema(required = true)]
    event: Option<String>,
}

/// A row an import refused: the row's cells as text, and why.
#[derive(Serialize, ToSchema)]
pub struct FailedRow {
    #[schema(required = true)]
    muid: Option<String>,
    #[schema(required = true)]
    karma: Option<String>,
    #[schema(required = true)]
    hashtag: Option<String>,
    #[schema(required = true)]
    month: Option<String>,
    #[schema(required = true)]
    week: Option<String>,
    #[schema(required = true)]
    description: Option<String>,
    #[schema(required = true)]
    event: Option<String>,
    /// Why the row was refused.
    error: String,
}

/// `POST import/`'s answer: the issued vouchers and the refused rows, in
/// file order.
#[derive(Serialize, ToSchema)]
pub struct ImportResult {
    /// The vouchers issued.
    #[serde(rename = "Success")]
    success: Vec<Issued>,
    /// The rows refused.
    #[serde(rename = "Failed")]
    failed: Vec<FailedRow>,
}

/// The vouchers' operations and schemas.
#[derive(OpenApi)]
#[openapi(
    paths(
        crate::read::list,
        crate::write::create,
        crate::write::edit,
        crate::write::remove,
        crate::import::import,
        crate::export::export,
        crate::template::download
    ),
    components(schemas(Voucher, Month, Week, CreateVoucher, EditVoucher, ImportForm, Issued, FailedRow, ImportResult)),
    tags((name = "vouchers", description = "Karma vouchers: claim tickets staff issue for karma the Discord bot pays \
        when the holder posts the code. Every operation needs the `voucher.manage` permission."))
)]
pub struct ApiDoc;
