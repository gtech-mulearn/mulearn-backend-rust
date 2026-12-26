use super::*;
use crate::jobs::mail::fake_smtp::Fake;
use crate::jobs::test_ctx::{ctx, drop_user, new_user, some_user};
use crate::testing::Env;

fn voucher() -> Voucher {
    Voucher {
        full_name: "Asha Menon".into(),
        email: "asha@x.org".into(),
        code: "MUKV-0000042".into(),
        karma: 250,
        month: "July".into(),
        week: Some("W2".into()),
        hashtag: "#internship".into(),
        claimed: false,
    }
}

#[test]
fn django_s_two_texts_byte_for_byte() {
    let v = voucher();
    let import = concat!(
        "Greetings from GTech MuLearn!\n            Great news! You are just one step away from claiming your ",
        "internship/contribution Karma points.\n\n            Name: Asha Menon\n            Email: asha@x.org\n\n",
        "            To claim your karma points copy this `voucher MUKV-0000042` and paste it #task-dropbox channel ",
        "along with your voucher image.\n            ",
    );
    let create = concat!(
        "Greetings from GTech \u{b5}Learn!\n\n            Great news! You are just one step away from claiming your ",
        "internship/contribution Karma points.\n            \n            Name: Asha Menon\n            Email: ",
        "asha@x.org\n            \n            To claim your karma points copy this `voucher MUKV-0000042` and paste it ",
        "#task-dropbox channel along with your voucher image.\n            ",
    );
    assert_eq!(text(Kind::Import, &v), import);
    assert_eq!(text(Kind::Create, &v), create);
    assert_eq!(text(Kind::Update, &v), create, "an edit sends the create text");
}

#[test]
fn kinds_month_lines_and_file_names() {
    assert_eq!(kind("import").unwrap(), Kind::Import);
    assert_eq!(kind("update").unwrap(), Kind::Update);
    assert!(!kind("Create").unwrap_err().retryable());
    assert_eq!(month_line("July", Some("W2")), "July/W2");
    assert_eq!(month_line("July", Some("")), "July");
    assert_eq!(month_line("July", None), "July");
    assert_eq!(filename("Asha Menon"), "Asha Menon.png");
    assert_eq!(filename("../a/\"b\"\r\n"), "..ab.png");
    assert_eq!(filename(" \t"), "voucher.png");
}

#[test]
fn the_mail_is_text_with_the_card() {
    let out = outgoing(Kind::Import, &voucher()).unwrap();
    assert_eq!((out.to.to_string().as_str(), out.subject.as_str()), ("asha@x.org", SUBJECT));
    let Body::TextWith(body, file) = out.body else { panic!("plain text with the card") };
    assert!(body.starts_with("Greetings from GTech MuLearn!"));
    assert_eq!((file.filename.as_str(), file.content_type), ("Asha Menon.png", "image/png"));
    assert!(file.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let card = card::draw(&Card {
        name: "Asha Menon",
        hashtag: "#internship",
        karma: "250",
        code: "MUKV-0000042",
        month: "July/W2",
    });
    assert_eq!(file.bytes, card, "the card shows the voucher's fields");
    assert!(outgoing(Kind::Create, &Voucher { email: "not an address".into(), ..voucher() }).is_err());
}

/// A voucher of a fresh holder; the holder's removal cascades to it.
async fn stored(env: &Env, claimed: bool) -> (String, String) {
    let holder = new_user(env, "lane-y-voucher").await;
    let admin = some_user(env).await;
    let task: String =
        sqlx::query_scalar("SELECT id FROM task_list ORDER BY id LIMIT 1").fetch_one(&env.core.pool).await.unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO voucher_log (id, code, user_id, task_id, karma, week, month, claimed, updated_by, updated_at, \
         created_by, created_at) VALUES (?, ?, ?, ?, 75, NULL, 'March', ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(&id)
    .bind(format!("LY{}", &id[..8]))
    .bind(&holder)
    .bind(&task)
    .bind(claimed)
    .bind(&admin)
    .bind(&admin)
    .execute(&env.core.pool)
    .await
    .unwrap();
    (holder, id)
}

#[tokio::test]
async fn the_holder_gets_the_card_unless_claimed_or_gone() {
    let Some(env) = Env::new().await else { return };
    let fake = Fake::start(&[421]).await;
    let ctx = ctx(&env, 0, |s| s.smtp = Some(fake.settings()));
    let (holder, id) = stored(&env, false).await;
    let call = |id: &str, kind: &str| VoucherArgs { voucher_id: id.into(), kind: kind.into() };

    assert!(SendVoucher.run(&ctx, call(&id, "import")).await.unwrap_err().retryable(), "421 is retried");
    SendVoucher.run(&ctx, call(&id, "import")).await.unwrap();
    let got = fake.accepted();
    assert_eq!(got.len(), 1);
    assert!(got[0].to[0].starts_with("lane-y-voucher-") && got[0].data.contains("image/png"));
    assert!(got[0].data.contains("Lane lane-y-voucher.png"), "named after the holder");

    let (claimed_holder, claimed) = stored(&env, true).await;
    SendVoucher.run(&ctx, call(&claimed, "create")).await.unwrap();
    SendVoucher.run(&ctx, call(&uuid::Uuid::new_v4().to_string(), "create")).await.unwrap();
    assert_eq!(fake.accepted().len(), 1, "no mail for a claimed or deleted voucher");
    assert!(!SendVoucher.run(&ctx, call(&id, "delete")).await.unwrap_err().retryable());
    drop_user(&env, &holder).await;
    drop_user(&env, &claimed_holder).await;
}
