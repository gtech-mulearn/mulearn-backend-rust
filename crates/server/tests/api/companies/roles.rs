//! The company side of the Company role (owner ruling Q4), called the way
//! the roles crate will call it, in its own transaction: a grant creates or
//! verifies the user's company and links its organisation, refusing a
//! rejected or deactivated one; a removal deactivates it (W4-COM-3,
//! W4-COM-10).

use axum::response::IntoResponse;
use companies::lifecycle::roles::{self, DEACTIVATED, Granted, REJECTED, REMARKS, Registration};
use notify::dispatch::Outbox;
use platform::Core;
use platform::envelope::ApiResult;
use serde_json::{Value, json};

use super::{Crew, audits, column, company, mark, note, notes, remarks};
use crate::common::{Fixture, Pending, adding_accounts, admin};

async fn grant(core: &Core, user: &Fixture, actor: &Fixture, name: &str) -> ApiResult<Granted> {
    let mut tx = core.pool.begin().await.unwrap();
    let mut out = Outbox::new(core);
    let reg = Registration { name, description: "Granted with the role." };
    let got = roles::grant(&mut tx, &mut out, &user.id, &actor.id, &reg).await;
    if got.is_ok() {
        out.commit(tx).await.unwrap();
    }
    got
}

async fn revoke(core: &Core, user: &Fixture, actor: &Fixture) -> Option<String> {
    let mut tx = core.pool.begin().await.unwrap();
    let mut out = Outbox::new(core);
    let got = roles::revoke(&mut tx, &mut out, &user.id, &actor.id).await.unwrap();
    out.commit(tx).await.unwrap();
    got
}

/// The body of a refused grant.
async fn refusal(got: ApiResult<Granted>) -> Value {
    let res = got.expect_err("refused").into_response();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn a_role_grant_verifies_and_a_removal_deactivates() {
    let _accounts = adding_accounts().await;
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let pool = core.pool.clone();
    let actor = admin(&pool).await;
    let crew = Crew::new(&pool, "role", 5).await;
    let m = mark("role");
    let made = match grant(&core, &crew.users[0], &actor, &m).await.unwrap() {
        Granted::Created(id) => id,
        other => panic!("{other:?}"),
    };
    assert_eq!(column(&pool, "company", "status", &made).await.as_deref(), Some("verified"));
    assert_eq!(column(&pool, "company", "slug", &made).await, Some(m.clone()));
    let org = column(&pool, "company", "org_id", &made).await.expect("an organisation is linked (W4-COM-3)");
    assert_eq!(column(&pool, "organization", "title", &org).await, Some(m.clone()));
    assert_eq!(
        audits(&pool, &made).await,
        [("COMPANY_VERIFY".to_owned(), actor.id.clone(), Value::Null, json!({"status": "verified"}))]
    );
    assert_eq!(remarks(&pool, &made).await, [("COMPANY_VERIFY".to_owned(), Some(REMARKS.to_owned()))]);
    let verified = |name: &str| note("Company Verified", &format!("\"{name}\" has been verified."));
    assert_eq!(notes(&pool, crew.id(0), &made).await, [verified(&m)]);
    let role: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_role_link rl JOIN role r ON r.id = rl.role_id
          WHERE rl.user_id = ? AND r.title = 'Company' AND rl.verified AND rl.is_active",
    )
    .bind(crew.id(0))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(role, 1);

    let pending_name = format!("{m}p");
    let (pending, kept) = company(&pool, &crew.users[1], "pending", &pending_name).await;
    assert_eq!(grant(&core, &crew.users[1], &actor, "ignored").await.unwrap(), Granted::Verified(pending.clone()));
    assert_eq!(column(&pool, "company", "status", &pending).await.as_deref(), Some("verified"));
    assert_eq!(column(&pool, "company", "org_id", &pending).await, Some(kept), "the org it has is kept");
    assert_eq!(column(&pool, "company", "name", &pending).await, Some(pending_name.clone()));
    assert_eq!(notes(&pool, crew.id(1), &pending).await, [verified(&pending_name)]);

    let (done, _) = company(&pool, &crew.users[2], "verified", &format!("{m}v")).await;
    assert_eq!(grant(&core, &crew.users[2], &actor, "ignored").await.unwrap(), Granted::AlreadyVerified(done.clone()));
    assert_eq!(audits(&pool, &done).await, [], "nothing changed");

    let (rejected, _) = company(&pool, &crew.users[3], "rejected", &format!("{m}r")).await;
    let body = refusal(grant(&core, &crew.users[3], &actor, "ignored").await).await;
    assert_eq!((&body["statusCode"], &body["message"]["general"][0]), (&json!(400), &json!(REJECTED)));
    assert_eq!(column(&pool, "company", "status", &rejected).await.as_deref(), Some("rejected"));
    let (off, _) = company(&pool, &crew.users[4], "deactivated", &format!("{m}d")).await;
    let body = refusal(grant(&core, &crew.users[4], &actor, "ignored").await).await;
    assert_eq!(body["message"]["general"][0], json!(DEACTIVATED));
    assert_eq!(column(&pool, "company", "status", &off).await.as_deref(), Some("deactivated"));

    assert_eq!(revoke(&core, &crew.users[2], &actor).await, Some(done.clone()));
    assert_eq!(column(&pool, "company", "status", &done).await.as_deref(), Some("deactivated"));
    let why = Some("deactivated by Company role removal".to_owned());
    assert_eq!(remarks(&pool, &done).await, [("COMPANY_DEACTIVATED".to_owned(), why)], "W4-COM-10");
    let gone = note("Company Deactivated", &format!("\"{m}v\" has been deactivated."));
    assert_eq!(notes(&pool, crew.id(2), &done).await, [gone]);
    assert_eq!(revoke(&core, &crew.users[3], &actor).await, None, "only a verified company is deactivated");
    assert_eq!(revoke(&core, &crew.users[2], &actor).await, None);
    crew.drop(&pool).await;
}
