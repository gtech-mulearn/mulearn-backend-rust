//! `register/` POST and PATCH and `status/`: the strict body, one
//! registration per account under the user's row lock (W4-COM-13), the
//! Admins told, a new slug on a rename only while never public (owner
//! ruling Q7) and a rejected registration sent back to review.

use companies::form::NAME_TAKEN;
use companies::register::{EXISTS, NO_REQUEST, NONE_FOUND, RESUBMITTED, SUBMITTED, UPDATED, USE_PROFILE};
use companies::rows::{SLA, completeness};
use platform::form::REQUIRED;
use serde_json::{Value, json};

use super::{C, Crew, DOC, coded, column, company, fields, mark, note, notes};
use crate::common::{TestApp, adding_accounts, admin, assert_whole_keys, at_once, fraction};

/// The write answer: every field null but these three.
fn written(name: &str, description: &str) -> Value {
    let mut v = json!({});
    for k in companies::form::NAMES {
        v[k] = Value::Null;
    }
    v["name"] = json!(name);
    v["description"] = json!(description);
    v["verification_document_url"] = json!(DOC);
    v
}

#[tokio::test]
async fn one_registration_per_account_and_its_status() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "reg", 2).await;
    let m = mark("reg");
    let (reg, status) = (format!("{C}/register/"), format!("{C}/status/"));
    coded(&t.get(&status, Some(crew.tok(0))).await, 404, NO_REQUEST);
    let res = t.json("POST", &reg, Some(crew.tok(0)), &json!({"name": m, "muid": "x"})).await;
    fields(&res, json!({"muid": ["Unknown field."]}));
    let res = t.json("POST", &reg, Some(crew.tok(0)), &json!({"logo": "javascript:alert(1)"})).await;
    fields(
        &res,
        json!({"name": [REQUIRED], "logo": ["Enter a valid URL."], "description": [REQUIRED],
               "verification_document_url": [REQUIRED]}),
    );
    let body = json!({"name": m, "description": "We build things.", "verification_document_url": DOC,
                      "tech_stack": ["Rust"], "founded_year": 2020});
    let res = t.waits_for_user(crew.id(0), "POST", &reg, Some(crew.tok(0)), &body).await;
    let mut want = written(&m, "We build things.");
    want["tech_stack"] = json!(["Rust"]);
    want["founded_year"] = json!(2020);
    assert_eq!(res.ok(), &want);
    assert_eq!(res.general(), Some(SUBMITTED));
    let id: String = sqlx::query_scalar("SELECT id FROM company WHERE company_user_id = ?")
        .bind(crew.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(column(&t.pool, "company", "status", &id).await.as_deref(), Some("pending"));
    assert_eq!(column(&t.pool, "company", "slug", &id).await, Some(m.clone()));
    assert_eq!(fraction(&t.pool, "company", "verification_requested_at", &id).await, Some(0), "whole seconds");
    let admin = admin(&t.pool).await;
    let pending = format!("\"{m}\" has registered and is awaiting your review.");
    assert_eq!(notes(&t.pool, &admin.id, &id).await, [note("Company Registration Pending", &pending)]);
    t.json("POST", &reg, Some(crew.tok(0)), &body).await.assert_bad(EXISTS);
    let other = json!({"name": m, "description": "Another.", "verification_document_url": DOC});
    fields(&t.json("POST", &reg, Some(crew.tok(1)), &other).await, json!({"name": [NAME_TAKEN]}));
    let res = t.get(&status, Some(crew.tok(0))).await;
    let d = res.ok();
    assert_eq!((&d["company_id"], &d["id"], &d["status"]), (&json!(id), &json!(id), &json!("pending")));
    assert_eq!((&d["slug"], &d["verification_sla_message"]), (&json!(m), &json!(SLA)));
    assert_eq!(d["profile_completeness"], completeness(4), "description, document, tech stack, year");
    assert_eq!(d["company_user_id"], crew.id(0));
    crew.drop(&t.pool).await;
}

/// Two registrations at once, both held behind the account's row: one
/// registers and the other finds it (W4-COM-13), with no deadlock 500.
#[tokio::test]
async fn two_registrations_at_once_register_one() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "rega", 1).await;
    let m = mark("rega");
    let mut held = t.pool.begin().await.unwrap();
    sqlx::query("SELECT id FROM `user` WHERE id = ? FOR UPDATE").bind(crew.id(0)).execute(&mut *held).await.unwrap();
    let body = |n: &str| json!({"name": format!("{m}{n}"), "description": "D.", "verification_document_url": DOC});
    let tok = crew.tok(0).to_owned();
    let path = format!("{C}/register/");
    let both = at_once(&t, "POST", &path, vec![(tok.clone(), body("a")), (tok, body("b"))]);
    let release = async move {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        held.rollback().await.unwrap();
    };
    let (statuses, ()) = tokio::join!(both, release);
    let mut codes: Vec<u16> = statuses.iter().map(axum::http::StatusCode::as_u16).collect();
    codes.sort_unstable();
    assert_eq!(codes, [200, 400]);
    let owned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM company WHERE company_user_id = ?")
        .bind(crew.id(0))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(owned, 1);
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn editing_a_registration_before_it_is_verified() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "rege", 2).await;
    let (m, other) = (mark("rege"), mark("rego"));
    let reg = format!("{C}/register/");
    coded(&t.json("PATCH", &reg, Some(crew.tok(0)), &json!({"name": m})).await, 404, NONE_FOUND);
    let (id, org) = company(&t.pool, &crew.users[0], "pending", &m).await;
    company(&t.pool, &crew.users[1], "pending", &other).await;
    let renamed = format!("{m}x");
    let res = t.json("PATCH", &reg, Some(crew.tok(0)), &json!({"name": renamed})).await;
    assert_eq!(res.general(), Some(UPDATED));
    assert_eq!(res.ok()["name"], json!(renamed));
    assert_eq!(column(&t.pool, "company", "slug", &id).await, Some(renamed.clone()), "pending: a new slug");
    assert_eq!(column(&t.pool, "organization", "title", &org).await, Some(renamed.clone()), "the org is renamed");
    fields(&t.json("PATCH", &reg, Some(crew.tok(0)), &json!({"name": other})).await, json!({"name": [NAME_TAKEN]}));
    fields(&t.json("PATCH", &reg, Some(crew.tok(0)), &json!({"slug": "x"})).await, json!({"slug": ["Unknown field."]}));
    let res = t.json("PATCH", &reg, Some(crew.tok(0)), &json!({"name": renamed})).await;
    assert_eq!(res.general(), Some(UPDATED), "its own name is not taken");
    sqlx::query("UPDATE company SET status = 'rejected', rejection_reason = 'Blurry scan' WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = t.json("PATCH", &reg, Some(crew.tok(0)), &json!({"description": "Clearer."})).await;
    assert_eq!(res.general(), Some(RESUBMITTED));
    assert_eq!(column(&t.pool, "company", "status", &id).await.as_deref(), Some("pending"));
    assert_eq!(column(&t.pool, "company", "rejection_reason", &id).await, None);
    let admin = admin(&t.pool).await;
    let pending = format!("\"{renamed}\" has registered and is awaiting your review.");
    assert_eq!(notes(&t.pool, &admin.id, &id).await, [note("Company Registration Pending", &pending)]);
    assert_whole_keys(&t.pool, &format!("{id}:resubmitted:")).await;
    sqlx::query("UPDATE company SET status = 'deactivated' WHERE id = ?").bind(&id).execute(&t.pool).await.unwrap();
    let res = t.json("PATCH", &reg, Some(crew.tok(0)), &json!({"name": format!("{m}y")})).await;
    assert_eq!(res.general(), Some(UPDATED));
    assert_eq!(column(&t.pool, "company", "slug", &id).await, Some(renamed), "a deactivated company keeps its slug");
    assert_eq!(column(&t.pool, "company", "name", &id).await, Some(format!("{m}y")));
    sqlx::query("UPDATE company SET status = 'verified' WHERE id = ?").bind(&id).execute(&t.pool).await.unwrap();
    t.json("PATCH", &reg, Some(crew.tok(0)), &json!({"name": m})).await.assert_bad(USE_PROFILE);
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn register_and_status_methods() {
    let Some(t) = TestApp::start().await else { return };
    let tok = crate::common::token(&crate::common::someone(&t.pool).await);
    crate::projects::assert_405(
        &t,
        Some(&tok),
        &[("GET", format!("{C}/register/")), ("PUT", format!("{C}/register/")), ("POST", format!("{C}/status/"))],
    )
    .await;
}
