//! Role create, edit and delete: titles, system roles, audit rows, caches
//! and Discord.

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{R, audits, drop_marked, link, mark, name, role, role_id};
use crate::common::{Pending, Res, TestApp, adding_accounts, admin, drop_account, someone, throwaway, token};

const DUPLICATE: &str = "A role with this title already exists.";

/// The first field-error dict of a 400.
#[track_caller]
fn field_errors(res: &Res) -> &Value {
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json);
    &res.json["message"]["general"][0]
}

/// An audit row's JSON, parsed.
fn parsed(text: Option<&String>) -> Option<Value> {
    text.map(|t| serde_json::from_str(t).unwrap())
}

/// Grants capability `kind` to role `role`.
async fn grant_kind(pool: &MySqlPool, kind: &str, role: &str, by: &str) {
    sqlx::query(
        "INSERT INTO dynamic_role (id, type, role, updated_by, updated_at, created_by, created_at)
         VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
    )
    .bind(kind)
    .bind(role)
    .bind(by)
    .bind(by)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_create_saves_the_trimmed_title_audits_and_tells_discord() {
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let title = format!("{m} new");
    let body = json!({"title": format!("  {title} "), "description": "made", "is_execom_role": true, "id": "chosen",
                      "created_by": "someone", "updated_by": "else", "members": 9});
    let res = t.json("POST", &format!("{R}/"), Some(&tok), &body).await;
    let data = res.ok()["data"].clone();
    let id = data["id"].as_str().unwrap().to_owned();
    assert_eq!(id.len(), 36);
    let who = name(&t.pool, &admin).await;
    assert_eq!(
        data,
        json!({"id": id, "updated_by": who, "created_by": who, "members": 0, "title": title, "description": "made",
               "updated_at": data["updated_at"], "created_at": data["created_at"], "is_execom_role": true})
    );
    assert!(data["updated_at"].as_str().unwrap().ends_with('Z'));
    let saved: (String, String, String, bool) =
        sqlx::query_as("SELECT title, created_by, updated_by, is_execom_role FROM role WHERE id = ?")
            .bind(&id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(saved, (title.clone(), admin.id.clone(), admin.id.clone(), true));
    let rows = audits(&t.pool, &id).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].0.as_str(), rows[0].1.as_str(), rows[0].2.as_deref()),
        ("ROLE_CREATE", admin.id.as_str(), None)
    );
    assert_eq!(
        parsed(rows[0].3.as_ref()),
        Some(json!({"title": title, "description": "made", "is_execom_role": true}))
    );
    t.upstream.wait_for_hook(&format!("role<|=|>create<|=|>{title}")).await;

    // A form body; the optional fields keep their defaults.
    let res = t.form("POST", &format!("{R}/"), Some(&tok), &format!("title={m}+form")).await;
    let data = &res.ok()["data"];
    assert_eq!((data["description"].clone(), data["is_execom_role"].clone()), (Value::Null, json!(false)));
    let res = t.json("POST", &format!("{R}/"), Some(&token(&someone(&t.pool).await)), &json!({"title": m})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m).await;
}

#[tokio::test]
async fn a_create_refuses_missing_long_taken_and_system_titles() {
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    role(&t.pool, &format!("{m} taken"), &admin).await;
    let post = |body: Value| {
        let (t, tok) = (&t, tok.clone());
        async move { t.json("POST", &format!("{R}/"), Some(&tok), &body).await }
    };

    let res = post(json!({"description": "no title"})).await;
    assert_eq!(*field_errors(&res), json!({"title": ["This field is required."]}));
    let res = post(json!({"title": "  "})).await;
    assert_eq!(*field_errors(&res), json!({"title": ["This field may not be blank."]}));
    let res = post(json!({"title": "x".repeat(76), "description": "y".repeat(301)})).await;
    assert_eq!(
        *field_errors(&res),
        json!({"title": ["Ensure this field has no more than 75 characters."],
               "description": ["Ensure this field has no more than 300 characters."]})
    );
    let res = post(json!({"title": format!("{m} ok"), "is_execom_role": "maybe"})).await;
    assert!(field_errors(&res)["is_execom_role"].is_array(), "{}", res.json);
    let res = post(json!([1])).await;
    assert!(field_errors(&res)["non_field_errors"].is_array(), "{}", res.json);
    post(json!({"title": format!("{} TAKEN", m.to_uppercase())})).await.assert_bad(DUPLICATE);
    for title in [
        "admins",
        "ADMÏNS",
        "Campus lead",
        "intern lead",
        "W3T igLEAD",
        "AI CampusIGLead",
        "ai campusigcolead",
        "AI CampusLead",
        "web ClusterIGLead",
    ] {
        let res = post(json!({"title": title})).await;
        res.assert_bad(&format!("'{title}' is reserved for a system role. Choose another title."));
    }
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM role WHERE title LIKE ?")
        .bind(format!("{m}%"))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(n, 1, "nothing was created");
    drop_marked(&t.pool, &m).await;
}

#[tokio::test]
async fn an_edit_renames_audits_and_clears_holder_and_capability_caches() {
    let Some(p) = Pending::new(&[]).await else { return };
    let core = p.core().await;
    let t = p.start().await;
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let (old, new) = (format!("{m} old"), format!("{m} renamed"));
    let r = role(&t.pool, &old, &admin).await;
    let holder = throwaway(&t.pool, "redit").await;
    link(&t.pool, &holder, &r, true).await;
    let kind = format!("{m} kind");
    grant_kind(&t.pool, &kind, &r, &admin.id).await;
    // Another process's caches, filled before the rename.
    assert!(core.permissions.roles(&holder.id).await.unwrap().contains(&old));
    assert!(core.permissions.capabilities().grants(&kind).await.unwrap().roles.contains(&old));

    let body = json!({"title": format!(" {new} "), "created_by": "x", "updated_by": "y", "members": 3, "id": "z"});
    let res = t.json("PATCH", &format!("{R}/{r}/"), Some(&tok), &body).await;
    let data = res.ok()["data"].clone();
    let who = name(&t.pool, &admin).await;
    assert_eq!(
        data,
        json!({"id": r, "updated_by": who, "created_by": who, "members": 1, "title": new, "description": "test role",
               "updated_at": data["updated_at"], "created_at": data["created_at"], "is_execom_role": false})
    );
    t.upstream.wait_for_hook(&format!("role<|=|>edit<|=|>{new}<|=|>{old}")).await;
    assert!(core.permissions.roles(&holder.id).await.unwrap().contains(&new), "holder cache cleared");
    assert!(core.permissions.capabilities().grants(&kind).await.unwrap().roles.contains(&new), "grants cleared");
    let rows = audits(&t.pool, &r).await;
    assert_eq!((rows.len(), rows[0].0.as_str()), (1, "ROLE_UPDATE"));
    assert_eq!(
        parsed(rows[0].2.as_ref()),
        Some(json!({"title": old, "description": "test role", "is_execom_role": false}))
    );
    assert_eq!(
        parsed(rows[0].3.as_ref()),
        Some(json!({"title": new, "description": "test role", "is_execom_role": false}))
    );

    // The same title again changes nothing: no audit row, no Discord edit.
    t.json("PATCH", &format!("{R}/{r}/"), Some(&tok), &json!({"title": new})).await.ok();
    assert_eq!(audits(&t.pool, &r).await.len(), 1);
    let res = t
        .json("PATCH", &format!("{R}/{r}/"), Some(&tok), &json!({"description": null, "is_execom_role": "true"}))
        .await;
    let data = &res.ok()["data"];
    assert_eq!((data["description"].clone(), data["is_execom_role"].clone()), (Value::Null, json!(true)));
    assert_eq!(audits(&t.pool, &r).await.len(), 2);
    let last = format!("{m} last");
    t.json("PATCH", &format!("{R}/{r}/"), Some(&tok), &json!({"title": last})).await.ok();
    t.upstream.wait_for_hook(&format!("role<|=|>edit<|=|>{last}<|=|>{new}")).await;
    let same = format!("role<|=|>edit<|=|>{new}<|=|>{new}");
    assert!(!t.upstream.hooks.lock().unwrap().contains(&same), "no edit message without a rename");
    // A change of case is the role's own title, not another's.
    let shout = last.to_uppercase();
    let res = t.json("PATCH", &format!("{R}/{r}/"), Some(&tok), &json!({"title": shout})).await;
    assert_eq!(res.ok()["data"]["title"], json!(shout));

    drop_marked(&t.pool, &m).await;
    drop_account(&t.pool, &holder).await;
}

#[tokio::test]
async fn system_roles_keep_their_titles_and_no_role_takes_one() {
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let patch = |id: String, body: Value| {
        let (t, tok) = (&t, tok.clone());
        async move { t.json("PATCH", &format!("{R}/{id}/"), Some(&tok), &body).await }
    };
    let lead = format!("{m}x IGLead");
    let sys = role(&t.pool, &lead, &admin).await;
    let no_rename = |title: &str| format!("The '{title}' role is a system role and cannot be renamed.");
    let no_delete = |title: &str| format!("The '{title}' role is a system role and cannot be deleted.");
    patch(sys.clone(), json!({"title": format!("{m} plain")})).await.assert_bad(&no_rename(&lead));
    let res = patch(sys.clone(), json!({"title": lead, "description": "kept title"})).await;
    assert_eq!(res.ok()["data"]["description"], "kept title");
    let res = t.json("DELETE", &format!("{R}/{sys}/"), Some(&tok), &json!({})).await;
    res.assert_bad(&no_delete(&lead));
    let admins = role_id(&t.pool, "Admins").await;
    let before: chrono::NaiveDateTime =
        sqlx::query_scalar("SELECT updated_at FROM role WHERE id = ?").bind(&admins).fetch_one(&t.pool).await.unwrap();
    patch(admins.clone(), json!({"title": "Admins x"})).await.assert_bad(&no_rename("Admins"));
    patch(admins.clone(), json!({"title": "admins"})).await.assert_bad(&no_rename("Admins"));
    let after: chrono::NaiveDateTime =
        sqlx::query_scalar("SELECT updated_at FROM role WHERE id = ?").bind(&admins).fetch_one(&t.pool).await.unwrap();
    assert_eq!(before, after, "the refused edits wrote nothing");
    let campus = role_id(&t.pool, "Campus Lead").await;
    let res = t.json("DELETE", &format!("{R}/{campus}/"), Some(&tok), &json!({})).await;
    res.assert_bad(&no_delete("Campus Lead"));

    let plain = role(&t.pool, &format!("{m} plain"), &admin).await;
    role(&t.pool, &format!("{m} other"), &admin).await;
    for title in ["Campus lead", "Foo CampusIGCoLead", "Mentor"] {
        let res = patch(plain.clone(), json!({"title": title})).await;
        res.assert_bad(&format!("'{title}' is reserved for a system role. Choose another title."));
    }
    patch(plain.clone(), json!({"title": format!("{} OTHER", m.to_uppercase())})).await.assert_bad(DUPLICATE);
    let res = patch(plain.clone(), json!({"title": ""})).await;
    assert_eq!(*field_errors(&res), json!({"title": ["This field may not be blank."]}));
    // Its own title in other case is not another role's.
    let res = patch(plain.clone(), json!({"title": format!("{m} PLAIN")})).await;
    assert_eq!(res.ok()["data"]["title"], format!("{m} PLAIN"));
    patch("no-such-role".into(), json!({"title": "x"})).await.assert_bad("Role not found.");
    let res = t.form("PATCH", &format!("{R}/no-such-role/"), Some(&tok), "").await;
    res.assert_bad("Role not found.");
    let res = t.json("PATCH", &format!("{R}/{plain}/"), Some(&token(&someone(&t.pool).await)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m).await;
}

#[tokio::test]
async fn a_delete_is_refused_while_in_use_and_audited_when_done() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let used = role(&t.pool, &format!("{m} used"), &admin).await;
    let holder = throwaway(&t.pool, "rdel").await;
    link(&t.pool, &holder, &used, false).await;
    grant_kind(&t.pool, &format!("{m} kind"), &used, &admin.id).await;
    let res = t.json("DELETE", &format!("{R}/{used}/"), Some(&tok), &json!({})).await;
    res.assert_bad("This role is in use (role links: 1, capability grants: 1) and cannot be deleted.");
    sqlx::query("DELETE FROM dynamic_role WHERE role = ?").bind(&used).execute(&t.pool).await.unwrap();
    let res = t.json("DELETE", &format!("{R}/{used}/"), Some(&tok), &json!({})).await;
    res.assert_bad("This role is in use (role links: 1) and cannot be deleted.");
    let res = t.json("DELETE", &format!("{R}/no-such-role/"), Some(&tok), &json!({})).await;
    res.assert_bad("Role not found.");
    let res = t.json("DELETE", &format!("{R}/{used}/"), Some(&token(&holder)), &json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    let free_title = format!("{m} free");
    let free = role(&t.pool, &free_title, &admin).await;
    let res = t.json("DELETE", &format!("{R}/{free}/"), Some(&tok), &json!({})).await;
    res.ok();
    assert_eq!(res.general(), Some("Role deleted successfully"));
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM role WHERE id = ?").bind(&free).fetch_one(&t.pool).await.unwrap();
    assert_eq!(left, 0);
    let rows = audits(&t.pool, &free).await;
    assert_eq!((rows.len(), rows[0].0.as_str(), rows[0].1.as_str()), (1, "ROLE_DELETE", admin.id.as_str()));
    assert_eq!(
        parsed(rows[0].2.as_ref()),
        Some(json!({"title": free_title, "description": "test role", "is_execom_role": false}))
    );
    t.upstream.wait_for_hook(&format!("role<|=|>delete<|=|>{free_title}")).await;

    sqlx::query("DELETE FROM system_action_log WHERE entity_id = ?").bind(&free).execute(&t.pool).await.unwrap();
    drop_marked(&t.pool, &m).await;
    drop_account(&t.pool, &holder).await;
}
