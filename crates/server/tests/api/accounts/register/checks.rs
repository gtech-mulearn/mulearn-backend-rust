//! What signup refuses, and the links it writes: interest groups and
//! referrals.

use accounts::register::form::{BAD_INVITE, BAD_REFERRER, CAMPUS_MENTOR, NO_REFERRER, ONLY_MENTORS};
use platform::Core;
use platform::django_cache::IG_LIST_VERSION;
use serde_json::{Value, json};

use super::{PATH, account, app, fields, forget, name, proof, role_id, rows};
use crate::common::{Res, TestApp};
use crate::email_verification::fresh_email;
use crate::groups::{drop_igs, insert_ig, serial};

/// A proven classic signup for `email` with `user` (the address and a
/// password added when missing) and the rest of `extra`.
async fn signup(core: &Core, t: &TestApp, email: &str, user: Value, extra: Value) -> Res {
    let mut body = extra;
    let mut user = user;
    user.as_object_mut().unwrap().entry("email").or_insert(json!(email));
    user.as_object_mut().unwrap().entry("password").or_insert(json!("long-enough"));
    body["user"] = user;
    body["email_verification_token"] = json!(proof(core, email));
    t.json("POST", PATH, None, &body).await
}

#[tokio::test]
async fn unknown_keys_are_refused_at_every_level() {
    let _adding = crate::common::adding_accounts().await;
    let Some((core, t)) = app().await else { return };
    let email = fresh_email("strict");
    let user = json!({"full_name": name("strict")});
    let res = signup(&core, &t, &email, user.clone(), json!({"organization": "x", "integration": {"a": 1}})).await;
    assert_eq!(fields(&res), json!({"organization": ["Unknown field."], "integration": ["Unknown field."]}));
    let mut mobile = user.clone();
    mobile["mobile"] = json!("9999999999");
    let res = signup(&core, &t, &email, mobile, json!({"referral": {"muid": "x", "code": "y"}})).await;
    assert_eq!(fields(&res), json!({"user": {"mobile": ["Unknown field."]}, "referral": {"code": ["Unknown field."]}}));
    assert!(account(&t.pool, &email).await.is_none());
}

#[tokio::test]
async fn every_field_error_comes_at_once() {
    let _adding = crate::common::adding_accounts().await;
    let Some((core, t)) = app().await else { return };
    let email = "not-an-address";
    let user = json!({
        "role": role_id(&t.pool, "Admins").await, "district": "no-such-district", "area_of_interest": "x",
        "gender": "male", "dob": "2001-13-01", "preferred_mentor_tier": "CAMPUS_MENTOR", "full_name": "",
    });
    let res = signup(&core, &t, email, user, json!({"referral": 5})).await;
    let admin = role_id(&t.pool, "Admins").await;
    assert_eq!(
        fields(&res),
        json!({
            "user": {
                "full_name": ["This field may not be blank."],
                "email": ["Enter a valid email address."],
                "dob": ["Date has wrong format. Use one of these formats instead: YYYY-MM-DD."],
                "gender": ["\"male\" is not a valid choice."],
                "role": [format!("Invalid pk \"{admin}\" - object does not exist.")],
                "district": ["Invalid pk \"no-such-district\" - object does not exist."],
                "area_of_interest": ["Expected a list of items but got type \"str\"."],
                "preferred_mentor_tier": [CAMPUS_MENTOR],
            },
            "referral": {"non_field_errors": ["Invalid data. Expected a dictionary, but got int."]},
        })
    );
    let res = signup(&core, &t, &fresh_email("nofields"), json!({}), json!({})).await;
    assert_eq!(fields(&res), json!({"user": {"full_name": ["This field is required."]}}));
}

#[tokio::test]
async fn a_mentor_type_needs_the_mentor_role() {
    let _adding = crate::common::adding_accounts().await;
    let Some((core, t)) = app().await else { return };
    let email = fresh_email("tier");
    let student = role_id(&t.pool, "Student").await;
    for user in [
        json!({"full_name": name("tier"), "preferred_mentor_tier": "IG_MENTOR"}),
        json!({"full_name": name("tier"), "preferred_mentor_tier": "IG_MENTOR", "role": student}),
    ] {
        let res = signup(&core, &t, &email, user, json!({})).await;
        assert_eq!(fields(&res), json!({"user": {"preferred_mentor_tier": [ONLY_MENTORS]}}));
    }
}

#[tokio::test]
async fn an_address_any_account_holds_is_taken() {
    let _adding = crate::common::adding_accounts().await;
    let Some((core, t)) = app().await else { return };
    let email = fresh_email("taken");
    signup(&core, &t, &email, json!({"full_name": name("taken")}), json!({})).await.ok();
    let (id, _) = account(&t.pool, &email).await.unwrap();
    sqlx::query("UPDATE `user` SET suspended_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = signup(&core, &t, &email, json!({"full_name": name("taken2")}), json!({})).await;
    assert_eq!(
        fields(&res),
        json!({"user": {"email": ["user with this email already exists."]}}),
        "suspended too (W2-REG-3)"
    );
    forget(&t.pool, &email).await;
}

#[tokio::test]
async fn racing_signups_for_one_address_never_fail_with_a_500() {
    let _adding = crate::common::adding_accounts().await;
    let Some((core, t)) = app().await else { return };
    let email = fresh_email("race");
    let body = |n: usize| {
        json!({"user": {"full_name": name(&format!("race{n}")), "email": email, "password": "long-enough"},
               "email_verification_token": proof(&core, &email)})
    };
    let tries: Vec<_> = (0..4).map(|n| t.spawn_json("POST", PATH, None, &body(n))).collect();
    let mut won = 0;
    for done in tries {
        let res = done.await.unwrap();
        if res.status == 200 {
            won += 1;
        } else {
            assert_eq!(fields(&res), json!({"user": {"email": ["user with this email already exists."]}}));
        }
    }
    assert_eq!(won, 1, "one account");
    forget(&t.pool, &email).await;
}

#[tokio::test]
async fn interest_groups_are_active_counted_once_and_capped() {
    let _adding = crate::common::adding_accounts().await;
    let Some((core, t)) = app().await else { return };
    let _serial = serial().await;
    let active: Vec<String> =
        sqlx::query_scalar("SELECT id FROM interest_group WHERE status = 'active' ORDER BY id LIMIT 4")
            .fetch_all(&t.pool)
            .await
            .unwrap();
    let mark = format!("Rs Signup IG {}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let author: String =
        sqlx::query_scalar("SELECT id FROM `user` ORDER BY id LIMIT 1").fetch_one(&t.pool).await.unwrap();
    let requested = insert_ig(&t.pool, &mark, &mark[mark.len() - 8..], "requested", &author, &json!([])).await;
    let email = fresh_email("groups");
    let with = |groups: Value| json!({"full_name": name("groups"), "area_of_interest": groups});
    let res = signup(&core, &t, &email, with(json!(active)), json!({})).await;
    assert_eq!(fields(&res), json!({"user": {"area_of_interest": ["Cannot select more than 3 interest groups"]}}));
    for wrong in [&requested, "no-such-group"] {
        let res = signup(&core, &t, &email, with(json!([active[0], wrong])), json!({})).await;
        let text = format!("Invalid pk \"{wrong}\" - object does not exist.");
        assert_eq!(fields(&res), json!({"user": {"area_of_interest": [text]}}));
    }
    core.django_cache.set_int("test", IG_LIST_VERSION, 7, 60).await;
    let picked = json!([active[1], active[0], active[1].to_uppercase(), active[0]]);
    signup(&core, &t, &email, with(picked), json!({})).await.ok();
    let (id, _) = account(&t.pool, &email).await.unwrap();
    let mut both = [active[0].clone(), active[1].clone()];
    both.sort();
    assert_eq!(rows(&t.pool, &id).await["groups"], format!("{}/LEARNER,{}/LEARNER", both[0], both[1]), "each once");
    // Group tests running alongside bump the same shared counter, so it
    // may have gone past 8; it only ever rises.
    let version = core.django_cache.get_int("test", IG_LIST_VERSION).await;
    assert!(version.is_some_and(|v| v >= 8), "Django's IG lists rebuilt: {version:?}");
    forget(&t.pool, &email).await;
    drop_igs(&t.pool, &mark).await;
}

#[tokio::test]
async fn a_referral_names_an_active_account_or_an_invite() {
    let _adding = crate::common::adding_accounts().await;
    let Some((core, t)) = app().await else { return };
    let referrer = fresh_email("referrer");
    let made = signup(&core, &t, &referrer, json!({"full_name": name("referrer")}), json!({})).await;
    let rid = made.ok()["data"]["id"].as_str().unwrap().to_owned();
    let rmuid = made.ok()["data"]["muid"].clone();
    let code = format!("rs-inv-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    sqlx::query(
        "INSERT INTO mucoin_invite_log (id, user_id, email, invite_code, created_by, created_at)
         VALUES (UUID(), ?, 'invitee@example.com', ?, ?, UTC_TIMESTAMP())",
    )
    .bind(&rid)
    .bind(&code)
    .bind(&rid)
    .execute(&t.pool)
    .await
    .unwrap();
    let email = fresh_email("referred");
    let user = || json!({"full_name": name("referred")});
    for (referral, errors) in [
        (json!({"user": "someone"}), json!({"non_field_errors": [NO_REFERRER]})),
        (json!({"muid": "nobody-rs@mulearn"}), json!({"muid": [BAD_REFERRER]})),
        (
            json!({"invite_code": "no-such-code", "is_coin": "maybe"}),
            json!({"invite_code": [BAD_INVITE], "is_coin": ["Must be a valid boolean."]}),
        ),
        (json!({"muid": ""}), json!({"muid": ["This field may not be blank."]})),
    ] {
        let res = signup(&core, &t, &email, user(), json!({"referral": referral})).await;
        assert_eq!(fields(&res), json!({"referral": errors}), "{referral}");
    }
    signup(&core, &t, &email, user(), json!({"referral": {"muid": rmuid, "invite_code": code}})).await.ok();
    let (id, _) = account(&t.pool, &email).await.unwrap();
    assert_eq!(rows(&t.pool, &id).await["referral"], format!("{rid}/1"), "the invite wins (W2-REG-39)");
    forget(&t.pool, &email).await;

    signup(&core, &t, &email, user(), json!({"referral": {"muid": rmuid}})).await.ok();
    let (id, _) = account(&t.pool, &email).await.unwrap();
    assert_eq!(rows(&t.pool, &id).await["referral"], format!("{rid}/0"));
    forget(&t.pool, &email).await;

    sqlx::query("UPDATE `user` SET suspended_at = UTC_TIMESTAMP() WHERE id = ?")
        .bind(&rid)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = signup(&core, &t, &email, user(), json!({"referral": {"muid": rmuid}})).await;
    assert_eq!(fields(&res), json!({"referral": {"muid": [BAD_REFERRER]}}), "only an active account refers");
    forget(&t.pool, &referrer).await;
}
