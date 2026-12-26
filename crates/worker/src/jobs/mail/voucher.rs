//! `mulearn_rs.vouchers.send_voucher_mail`: the karma voucher mail Django
//! sent inside the import and create routes
//! (`api/dashboard/karma_voucher/karma_voucher_view.py`), queued by
//! `vouchers` after the commit (W5-KV-4).
//!
//! Django's mail: subject "Congratulations on earning Karma points!", a
//! plain text body (the import's text or the create route's, which differ),
//! and the card ([`super::card`]) attached as `<full name>.jpg`. Here the
//! card is a PNG named `<full name>.png`, the month alone when the week is
//! empty (W5-KV-13), and a voucher deleted or claimed since it was queued
//! gets no mail.

use std::time::Duration;

use serde::Deserialize;
use vouchers::mail::Kind;

use super::card::{self, Card};
use super::smtp::{self, Attachment, Body, Outgoing};
use crate::registry::{Ctx, Job, JobError, Retry};

/// Django's subject.
pub const SUBJECT: &str = "Congratulations on earning Karma points!";

/// The voucher job.
pub struct SendVoucher;

/// Its arguments (`vouchers::mail::job`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoucherArgs {
    /// `voucher_log.id`.
    pub voucher_id: String,
    /// `create`, `import` or `update`.
    pub kind: String,
}

/// What the mail shows of a voucher.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Voucher {
    /// The holder's `full_name`.
    pub full_name: String,
    /// The holder's `email`.
    pub email: String,
    /// `code`.
    pub code: String,
    /// `karma`.
    pub karma: i64,
    /// `month`.
    pub month: String,
    /// `week`.
    pub week: Option<String>,
    /// The task's `hashtag`.
    pub hashtag: String,
    /// `claimed`.
    pub claimed: bool,
}

impl Job for SendVoucher {
    const NAME: &'static str = vouchers::mail::TASK;
    const PARAMS: &'static [&'static str] = &["voucher_id", "kind"];
    const DEADLINE: Duration = super::DEADLINE;
    const RETRY: Retry = super::RETRY;
    type Args = VoucherArgs;

    async fn run(&self, ctx: &Ctx, args: VoucherArgs) -> Result<(), JobError> {
        let kind = kind(&args.kind)?;
        let row: Option<Voucher> = sqlx::query_as(
            "SELECT COALESCE(u.full_name, '') AS full_name, COALESCE(u.email, '') AS email, v.code, \
             CAST(v.karma AS SIGNED) AS karma, v.month, v.week, COALESCE(t.hashtag, '') AS hashtag, \
             v.claimed \
             FROM voucher_log v JOIN `user` u ON u.id = v.user_id JOIN task_list t ON t.id = v.task_id WHERE v.id = ?",
        )
        .bind(&args.voucher_id)
        .fetch_optional(&ctx.core.pool)
        .await?;
        let Some(voucher) = row.filter(|v| !v.claimed) else {
            tracing::info!("voucher deleted or claimed since: no mail");
            return Ok(());
        };
        smtp::send(ctx.core.settings.smtp.as_ref(), outgoing(kind, &voucher)?).await
    }
}

/// The [`Kind`] named `text`.
///
/// # Errors
/// No such kind.
pub fn kind(text: &str) -> Result<Kind, JobError> {
    [Kind::Create, Kind::Import, Kind::Update]
        .into_iter()
        .find(|k| k.as_str() == text)
        .ok_or_else(|| JobError::fail(anyhow::anyhow!("bad kind")))
}

/// Django's text of `kind` for `v`.
pub fn text(kind: Kind, v: &Voucher) -> String {
    let (name, email, code) = (&v.full_name, &v.email, &v.code);
    let pad = "            ";
    match kind {
        Kind::Import => format!(
            "Greetings from GTech MuLearn!\n{pad}Great news! You are just one step away from claiming your \
             internship/contribution Karma points.\n\n{pad}Name: {name}\n{pad}Email: {email}\n\n{pad}To claim your \
             karma points copy this `voucher {code}` and paste it #task-dropbox channel along with your voucher \
             image.\n{pad}"
        ),
        Kind::Create | Kind::Update => format!(
            "Greetings from GTech \u{b5}Learn!\n\n{pad}Great news! You are just one step away from claiming your \
             internship/contribution Karma points.\n{pad}\n{pad}Name: {name}\n{pad}Email: {email}\n{pad}\n{pad}To \
             claim your karma points copy this `voucher {code}` and paste it #task-dropbox channel along with your \
             voucher image.\n{pad}"
        ),
    }
}

/// The card's month line: `month/week`, or the month alone when the week
/// is empty (W5-KV-13; Django printed "July/None").
pub fn month_line(month: &str, week: Option<&str>) -> String {
    match week {
        Some(w) if !w.is_empty() => format!("{month}/{w}"),
        _ => month.to_owned(),
    }
}

/// The attachment's name: the holder's name without path separators,
/// quotes or control characters, then `.png`.
pub fn filename(full_name: &str) -> String {
    let name: String = full_name.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\' | '"')).collect();
    format!("{}.png", if name.trim().is_empty() { "voucher" } else { name.trim() })
}

/// The mail of `kind` for `v`.
///
/// # Errors
/// The holder's address is not one address.
pub fn outgoing(kind: Kind, v: &Voucher) -> Result<Outgoing, JobError> {
    let to = smtp::address(&v.email)?;
    let karma = v.karma.to_string();
    let month = month_line(&v.month, v.week.as_deref());
    let png =
        card::draw(&Card { name: &v.full_name, hashtag: &v.hashtag, karma: &karma, code: &v.code, month: &month });
    let file = Attachment { filename: filename(&v.full_name), content_type: "image/png", bytes: png };
    Ok(Outgoing { to, subject: SUBJECT.into(), body: Body::TextWith(text(kind, v), file) })
}

#[cfg(test)]
#[path = "voucher_tests.rs"]
mod tests;
