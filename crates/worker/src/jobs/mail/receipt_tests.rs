use super::*;
use crate::jobs::mail::fake_smtp::Fake;
use crate::jobs::test_ctx::{ctx, some_user};
use crate::testing::Env;

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn args(donation_id: &str, email: &str) -> ReceiptArgs {
    ReceiptArgs {
        donation_id: donation_id.into(),
        kind: "recurring".into(),
        email: email.into(),
        invoice_number: "MUL20260102030405".into(),
        invoice_pdf: b64(b"%PDF-1.4 receipt"),
    }
}

#[test]
fn arguments_are_checked_before_anything_is_read() {
    let (kind, pdf) = parse(&args("d", "a@x.org")).unwrap();
    assert_eq!((kind, pdf.as_slice()), (Kind::Recurring, &b"%PDF-1.4 receipt"[..]));
    assert_eq!(parse(&ReceiptArgs { kind: "one-time".into(), ..args("d", "a") }).unwrap().0, Kind::OneTime);
    let bad = [
        ReceiptArgs { kind: "monthly".into(), ..args("d", "a") },
        ReceiptArgs { invoice_number: "MUL2026".into(), ..args("d", "a") },
        ReceiptArgs { invoice_number: "INV20260102030405".into(), ..args("d", "a") },
        ReceiptArgs { invoice_number: "MUL2026010203040x".into(), ..args("d", "a") },
        ReceiptArgs { invoice_number: "MUL2026010203040".into(), ..args("d", "a") },
        ReceiptArgs { invoice_number: "MUL202601020304050".into(), ..args("d", "a") },
        ReceiptArgs { invoice_pdf: "not base64!".into(), ..args("d", "a") },
        ReceiptArgs { invoice_pdf: b64(b"<html>"), ..args("d", "a") },
        ReceiptArgs { invoice_pdf: b64(&[b"%PDF-".as_slice(), &vec![0; MAX_PDF]].concat()), ..args("d", "a") },
    ];
    for a in bad {
        assert!(!parse(&a).unwrap_err().retryable(), "{a:?}");
    }
    let mut big = vec![0_u8; MAX_PDF];
    big[..5].copy_from_slice(b"%PDF-");
    assert_eq!(parse(&ReceiptArgs { invoice_pdf: b64(&big), ..args("d", "a") }).unwrap().1.len(), MAX_PDF);
}

#[test]
fn the_address_must_be_the_donor_s_case_aside() {
    assert!(same_address("Asha@X.org", "asha@x.ORG"));
    assert!(!same_address("asha@x.org", "asha@y.org"));
    assert!(!same_address("", ""), "a donor without an address matches nothing");
    assert!(!same_address("jöhn@x.org", "john@x.org"), "no accent folding");
}

#[test]
fn the_mail_has_the_kind_s_subject_and_the_receipt() {
    let out = outgoing(Kind::OneTime, "a@x.org", b"%PDF-1".to_vec()).unwrap();
    assert_eq!((out.to.to_string().as_str(), out.subject.as_str()), ("a@x.org", Kind::OneTime.subject()));
    let Body::HtmlWith(html, file) = out.body else { panic!("HTML with the receipt") };
    assert!(html.contains("<html") && !html.contains("{%"));
    assert_eq!(
        (file.filename.as_str(), file.content_type, file.bytes.as_slice()),
        (FILENAME, "application/pdf", &b"%PDF-1"[..])
    );
    assert!(outgoing(Kind::Recurring, "two@x.org, three@x.org", vec![]).is_err());
}

/// A donor of `email` with one donation; both are removed by [`forget`].
async fn donation(env: &Env, email: &str) -> (String, String) {
    let (donor, donation) = (uuid::Uuid::new_v4().to_string(), uuid::Uuid::new_v4().to_string());
    let admin = some_user(env).await;
    sqlx::query(
        "INSERT INTO donor (id, payment_id, payment_method, amount, currency, name, email, created_by, created_at) \
         VALUES (?, ?, 'card', 10, 'INR', 'Lane Y', ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&donor)
    .bind(format!("pay_{}", &donor[..8]))
    .bind(email)
    .bind(&admin)
    .execute(&env.core.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO donation (id, donor_id, order_id, payment_id, payment_method, amount, currency, donation_type, \
         is_paid, created_at, donation_name, payment_status) \
         VALUES (?, ?, ?, ?, 'card', 10, 'INR', 'one-time', 1, UTC_TIMESTAMP(), 'Lane Y', 'captured')",
    )
    .bind(&donation)
    .bind(&donor)
    .bind(format!("order_{}", &donation[..8]))
    .bind(format!("pay_{}", &donation[..8]))
    .execute(&env.core.pool)
    .await
    .unwrap();
    (donor, donation)
}

async fn forget(env: &Env, (donor, donation): (String, String)) {
    sqlx::query("DELETE FROM donation WHERE id = ?").bind(donation).execute(&env.core.pool).await.unwrap();
    sqlx::query("DELETE FROM donor WHERE id = ?").bind(donor).execute(&env.core.pool).await.unwrap();
}

#[tokio::test]
async fn the_donor_gets_the_receipt_and_no_one_else_does() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start(&[451]).await;
    let rows = donation(&env, "Donor.Y@Mulearn.test").await;
    let ctx = ctx(&env, 0, |s| s.smtp = Some(fake.settings()));
    let job = SendReceipt;

    let busy = job.run(&ctx, args(&rows.1, "donor.y@mulearn.test")).await.unwrap_err();
    assert!(busy.retryable(), "a busy server is retried");
    job.run(&ctx, args(&rows.1, "donor.y@mulearn.test")).await.unwrap();
    let got = fake.accepted();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].to, ["donor.y@mulearn.test"]);
    assert!(got[0].data.contains(FILENAME) && got[0].data.contains("application/pdf"));

    let stranger = job.run(&ctx, args(&rows.1, "someone@else.test")).await.unwrap_err();
    assert!(!stranger.retryable() && stranger.to_string().contains("not the donor"));
    let missing = job.run(&ctx, args(&uuid::Uuid::new_v4().to_string(), "donor.y@mulearn.test")).await.unwrap_err();
    assert!(!missing.retryable());
    assert_eq!(fake.accepted().len(), 1, "nothing else was sent");
    forget(&env, rows).await;
}
