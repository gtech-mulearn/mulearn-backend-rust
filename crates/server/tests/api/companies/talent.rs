//! `mulearners/` and its shortlist: who may read them, the row without an
//! email (E-Q2), the filters, and the shortlist's add, duplicate and remove.

use axum::http::StatusCode;
use companies::actor::MENTOR_INACTIVE;
use companies::staff::NO_PROFILE;
use serde_json::{Value, json};

use super::kit::{college, drop_org, member, public};
use super::{C, Crew, anonymous, coded, column, company, done, link, mark, mentor};
use crate::common::{TestApp, adding_accounts, fraction};

const OWNER: usize = 0;
const CO: usize = 1;
const MENTOR: usize = 2;
const IDLE: usize = 3;
const STRANGER: usize = 4;
const SHOWN: usize = 5;
const HIDDEN: usize = 6;

#[tokio::test]
async fn the_directory_shows_public_learners_without_email() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "tal", 7).await;
    let (cid, org) = company(&t.pool, &crew.users[OWNER], "verified", &mark("tal")).await;
    link(&t.pool, &cid, &crew.users[CO], &crew.users[OWNER], "Accepted").await;
    mentor(&t.pool, &crew.users[MENTOR], &org, true).await;
    mentor(&t.pool, &crew.users[IDLE], &org, false).await;
    let campus = mark("college");
    let col = college(&t.pool, &crew.users[OWNER], &campus).await;
    public(&t.pool, &crew.users[SHOWN], 42).await;
    member(&t.pool, &crew.users[SHOWN], &col, Some("2027")).await;
    member(&t.pool, &crew.users[HIDDEN], &col, Some("2027")).await;
    sqlx::query(
        "INSERT INTO user_lvl_link (id, user_id, level_id, updated_by, updated_at, created_by, created_at)
         SELECT UUID(), ?, id, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP() FROM level WHERE level_order = 2 LIMIT 1",
    )
    .bind(crew.id(SHOWN))
    .bind(crew.id(SHOWN))
    .bind(crew.id(SHOWN))
    .execute(&t.pool)
    .await
    .unwrap();

    let name = column(&t.pool, "user", "full_name", crew.id(SHOWN)).await;
    let path = format!("{C}/mulearners/?college={campus}");
    for who in [OWNER, CO, MENTOR] {
        let res = t.get(&path, Some(crew.tok(who))).await;
        assert_eq!(res.status, StatusCode::OK, "{who}: {}", res.json);
        let data = res.ok()["data"].as_array().unwrap().clone();
        assert_eq!(data.len(), 1, "{}", res.json);
        assert_eq!(
            data[0],
            json!({
                "id": crew.id(SHOWN),
                "full_name": name,
                "muid": crew.users[SHOWN].muid,
                "karma": 42,
                "level": 2,
                "college": campus,
                "department": null,
                "graduation_year": "2027",
            })
        );
        assert_eq!(res.ok()["pagination"]["count"], 1, "{}", res.json);
    }
    coded(&t.get(&path, Some(crew.tok(IDLE))).await, 403, MENTOR_INACTIVE);
    coded(&t.get(&path, Some(crew.tok(STRANGER))).await, 403, NO_PROFILE);
    anonymous(&t.get(&path, None).await);

    let tok = Some(crew.tok(OWNER));
    let only = |q: &str| format!("{path}&{q}");
    for (q, n) in [
        ("min_karma=42", 1),
        ("min_karma=43", 0),
        ("max_karma=41", 0),
        ("graduation_year=2027", 1),
        ("graduation_year=2028", 0),
        ("level=2", 1),
        ("level=3", 0),
        (&*format!("search={}", crew.users[SHOWN].muid), 1),
        ("search=nobody-w4c", 0),
    ] {
        let res = t.get(&only(q), tok).await;
        assert_eq!(res.ok()["data"].as_array().unwrap().len(), n, "{q}: {}", res.json);
    }
    let res = t.get(&only("min_karma=lots"), tok).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(res.json["message"]["error_code"], "INVALID_FILTER_VALUE", "{}", res.json);

    drop_org(&t.pool, &col).await;
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn the_shortlist_adds_refuses_duplicates_and_removes() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "tsl", 7).await;
    let (cid, org) = company(&t.pool, &crew.users[OWNER], "verified", &mark("tsl")).await;
    link(&t.pool, &cid, &crew.users[CO], &crew.users[OWNER], "Accepted").await;
    mentor(&t.pool, &crew.users[MENTOR], &org, true).await;
    mentor(&t.pool, &crew.users[IDLE], &org, false).await;
    public(&t.pool, &crew.users[SHOWN], 7).await;
    let list = format!("{C}/mulearners/shortlist/");
    let tok = Some(crew.tok(OWNER));

    let add = |user: Value, note: Value| json!({"user_id": user, "note": note});
    for who in [IDLE, STRANGER] {
        let res = t.json("POST", &list, Some(crew.tok(who)), &add(json!(crew.id(SHOWN)), json!(null))).await;
        coded(&res, 403, if who == IDLE { MENTOR_INACTIVE } else { NO_PROFILE });
    }
    for user in [json!(crew.id(HIDDEN)), json!("missing"), json!(""), json!(null)] {
        coded(&t.json("POST", &list, tok, &add(user, json!(null))).await, 404, "User not found.");
    }
    let long = "n".repeat(501);
    let res = t.json("POST", &list, tok, &add(json!(crew.id(SHOWN)), json!(long))).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert!(res.json["message"]["note"].is_array(), "{}", res.json);

    let res = t.json("POST", &list, Some(crew.tok(MENTOR)), &add(json!(crew.id(SHOWN)), json!("Strong"))).await;
    done(&res, "Learner added to shortlist successfully.");
    let pick: String =
        sqlx::query_scalar("SELECT id FROM company_talent_shortlist WHERE company_id = ? AND user_id = ?")
            .bind(&cid)
            .bind(crew.id(SHOWN))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(fraction(&t.pool, "company_talent_shortlist", "created_at", &pick).await, Some(0), "whole seconds");
    let res = t.json("POST", &list, tok, &add(json!(crew.id(SHOWN)), json!(null))).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    assert_eq!(res.general(), Some("This learner is already on your shortlist."), "{}", res.json);

    for who in [OWNER, CO, MENTOR] {
        let res = t.get(&list, Some(crew.tok(who))).await;
        let data = res.ok()["data"].as_array().unwrap().clone();
        assert_eq!(data.len(), 1, "{}", res.json);
        assert_eq!(data[0]["id"], crew.id(SHOWN));
        assert_eq!(data[0]["karma"], 7);
        assert_eq!(data[0]["shortlist_note"], "Strong");
        assert!(data[0].get("email").is_none(), "{}", res.json);
    }
    coded(&t.get(&list, Some(crew.tok(STRANGER))).await, 403, NO_PROFILE);
    coded(&t.get(&list, Some(crew.tok(IDLE))).await, 403, MENTOR_INACTIVE);

    sqlx::query("UPDATE user_settings SET is_public = 0 WHERE user_id = ?")
        .bind(crew.id(SHOWN))
        .execute(&t.pool)
        .await
        .unwrap();
    assert_eq!(t.get(&list, tok).await.ok()["data"], json!([]));
    sqlx::query("UPDATE user_settings SET is_public = 1 WHERE user_id = ?")
        .bind(crew.id(SHOWN))
        .execute(&t.pool)
        .await
        .unwrap();

    let one = format!("{list}{}/", crew.id(SHOWN));
    coded(&t.json("DELETE", &one, Some(crew.tok(STRANGER)), &json!({})).await, 403, NO_PROFILE);
    let res = t.json("DELETE", &one, Some(crew.tok(CO)), &json!({})).await;
    done(&res, "Learner removed from shortlist successfully.");
    coded(&t.json("DELETE", &one, tok, &json!({})).await, 404, "Shortlist entry not found.");
    assert_eq!(t.get(&list, tok).await.ok()["data"], json!([]));

    let res = t.json("POST", &list, tok, &json!({"user_id": crew.id(SHOWN)})).await;
    done(&res, "Learner added to shortlist successfully.");
    let res = t.get(&list, tok).await;
    assert_eq!(res.ok()["data"][0]["shortlist_note"], Value::Null, "{}", res.json);
    crew.drop(&t.pool).await;
}
