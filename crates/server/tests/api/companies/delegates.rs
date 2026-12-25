//! Co-admins (`admin-link/...`): the owner invites by `muid`, at most five
//! held, counted under the company's row lock (W4-COM-13); the invitee
//! answers with a real boolean (W4-COM-11); co-admins see the list and may
//! leave; the owner revokes or cancels; each side is told.

use companies::delegates::{NO_ACCESS, NO_OWN};
use serde_json::json;

use super::{C, Crew, coded, column, company, done, fields, link, mark, mentor, note, notes};
use crate::common::{TestApp, adding_accounts, assert_whole_keys, fraction, json_request};

/// Asserts that link `l`'s `columns` and its notice keys hold whole seconds
/// (Django's `get_current_utc_time()`).
async fn whole(pool: &sqlx::MySqlPool, l: &str, columns: &[&str]) {
    for c in columns {
        assert_eq!(fraction(pool, "company_admin_link", c, l).await, Some(0), "{c}");
    }
    assert_whole_keys(pool, l).await;
}

#[tokio::test]
async fn inviting_answering_and_leaving() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "dlg", 4).await;
    let m = mark("dlg");
    let (id, org) = company(&t.pool, &crew.users[0], "verified", &m).await;
    mentor(&t.pool, &crew.users[3], &org, true).await;
    let invite = format!("{C}/admin-link/");
    let send = |i: usize, muid: &str| {
        let (t, tok, invite, body) = (&t, crew.tok(i).to_owned(), &invite, json!({"muid": muid}));
        async move { t.json("POST", invite, Some(&tok), &body).await }
    };
    coded(&send(2, &crew.users[1].muid).await, 403, NO_OWN);
    coded(&send(3, &crew.users[1].muid).await, 403, NO_OWN);
    coded(&send(0, "nobody@mulearn").await, 404, "Delegate user not found.");
    coded(&t.json("POST", &invite, Some(crew.tok(0)), &json!({})).await, 404, "Delegate user not found.");
    send(0, &crew.users[0].muid).await.assert_bad("You are already the owner.");
    done(&send(0, &crew.users[1].muid).await, "Delegate invited successfully. Awaiting their acceptance.");
    let l: String = sqlx::query_scalar("SELECT id FROM company_admin_link WHERE company_id = ? AND user_id = ?")
        .bind(&id)
        .bind(crew.id(1))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(column(&t.pool, "company_admin_link", "status", &l).await.as_deref(), Some("Pending"));
    coded(&t.get(&format!("{C}/profile/"), Some(crew.tok(1))).await, 404, companies::profile::NOT_FOUND);
    let invited =
        note("Company Delegate Invitation", &format!("Throwaway has invited you to be an approval delegate for {m}."));
    assert_eq!(notes(&t.pool, crew.id(1), &id).await, [invited]);
    let res = t.get(&format!("{C}/admin-link/invitations/"), Some(crew.tok(1))).await;
    let mut seen = res.ok().clone();
    assert!(seen[0].as_object_mut().unwrap().remove("invited_at").is_some_and(|v| v.is_string()));
    assert_eq!(
        seen,
        json!([{"id": l, "company_id": id, "company_name": m, "company_logo": null, "invited_by_name": "Throwaway"}])
    );
    let respond = format!("{C}/admin-link/{l}/respond/");
    coded(&t.json("POST", &respond, Some(crew.tok(2)), &json!({})).await, 404, "Pending invitation not found.");
    for wrong in [json!("false"), json!(0), json!(null)] {
        let res = t.json("POST", &respond, Some(crew.tok(1)), &json!({"accept": wrong})).await;
        fields(&res, json!({"accept": ["Must be a valid boolean."]}));
    }
    done(
        &t.json("POST", &respond, Some(crew.tok(1)), &json!({"accept": false})).await,
        "Invitation declined successfully.",
    );
    assert_eq!(column(&t.pool, "company_admin_link", "status", &l).await.as_deref(), Some("Declined"));
    coded(&t.get(&format!("{C}/profile/"), Some(crew.tok(1))).await, 404, companies::profile::NOT_FOUND);
    coded(&t.json("POST", &respond, Some(crew.tok(1)), &json!({})).await, 404, "Pending invitation not found.");
    done(&send(0, &crew.users[1].muid).await, "Delegate invited successfully. Awaiting their acceptance.");
    let links: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM company_admin_link WHERE company_id = ?")
        .bind(&id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(links, 1, "a second invitation reuses the link");
    assert_eq!(column(&t.pool, "company_admin_link", "responded_at", &l).await, None);
    let form = crate::common::request("POST", &respond, Some(crew.tok(1)))
        .header("content-type", "application/x-www-form-urlencoded")
        .body(axum::body::Body::from("accept=true"))
        .unwrap();
    done(&t.call(form).await, "Invitation accepted successfully.");
    send(0, &crew.users[1].muid).await.assert_bad("This user is already an accepted delegate.");
    let list = format!("{C}/admin-link/list/");
    let owner_view = t.get(&list, Some(crew.tok(0))).await.ok().clone();
    assert_eq!(t.get(&list, Some(crew.tok(1))).await.ok(), &owner_view, "a co-admin sees the list");
    let row = &owner_view[0];
    assert_eq!(
        (&row["id"], &row["user_muid"], &row["status"], &row["invited_by_name"], &row["revoked_at"]),
        (&json!(l), &json!(crew.users[1].muid), &json!("Accepted"), &json!("Throwaway"), &json!(null))
    );
    assert!(row["responded_at"].is_string());
    coded(&t.get(&list, Some(crew.tok(3))).await, 403, NO_ACCESS);
    coded(&t.get(&list, Some(crew.tok(2))).await, 403, NO_ACCESS);
    assert_eq!(t.get(&format!("{C}/profile/"), Some(crew.tok(1))).await.ok()["id"], json!(id));
    let leave = format!("{C}/admin-link/{l}/leave/");
    let not_theirs = t.json("DELETE", &leave, Some(crew.tok(0)), &json!({})).await;
    coded(&not_theirs, 404, "Accepted delegate link not found.");
    done(
        &t.json("DELETE", &leave, Some(crew.tok(1)), &json!({})).await,
        "You have left as a company delegate successfully.",
    );
    assert_eq!(column(&t.pool, "company_admin_link", "status", &l).await.as_deref(), Some("Revoked"));
    assert_eq!(column(&t.pool, "company_admin_link", "revoked_by_id", &l).await, Some(crew.id(1).to_owned()));
    whole(&t.pool, &l, &["invited_at", "responded_at", "revoked_at"]).await;
    let left = note("Company Delegate Left", &format!("Throwaway has left as an approval delegate for {m}."));
    assert_eq!(notes(&t.pool, crew.id(0), &id).await, [left]);
    crate::projects::assert_405(
        &t,
        Some(crew.tok(0)),
        &[
            ("GET", invite.clone()),
            ("POST", list.clone()),
            ("POST", format!("{C}/admin-link/invitations/")),
            ("GET", respond),
            ("POST", leave),
            ("GET", format!("{C}/admin-link/{l}/")),
        ],
    )
    .await;
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn the_cap_and_revoking() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "dlgc", 8).await;
    let m = mark("dlgc");
    let owner = &crew.users[0];
    let (id, _) = company(&t.pool, owner, "verified", &m).await;
    let mut links = vec![String::new()];
    for u in &crew.users[1..=4] {
        links.push(link(&t.pool, &id, u, owner, if links.len() % 2 == 0 { "Accepted" } else { "Pending" }).await);
    }
    let invite = format!("{C}/admin-link/");
    let body = |i: usize| json!({"muid": crew.users[i].muid});
    let lock = "SELECT id FROM company WHERE id = ? FOR UPDATE";
    let res = t
        .behind_rows(lock, &id, json_request("POST", &invite, Some(crew.tok(0)), &body(6)), async {
            link(&t.pool, &id, &crew.users[5], owner, "Pending").await;
        })
        .await;
    let full = "You already have 5 accepted/pending delegates. Revoke one before inviting another.";
    coded(&res, 429, full);
    done(
        &t.json("POST", &invite, Some(crew.tok(0)), &body(1)).await,
        "Delegate invited successfully. Awaiting their acceptance.",
    );
    let revoke = |l: &str| format!("{C}/admin-link/{l}/");
    coded(&t.json("DELETE", &revoke(&links[1]), Some(crew.tok(2)), &json!({})).await, 403, NO_OWN);
    done(&t.json("DELETE", &revoke(&links[1]), Some(crew.tok(0)), &json!({})).await, "Invitation cancelled.");
    assert_eq!(notes(&t.pool, crew.id(1), &id).await.len(), 1, "only the invitation");
    done(&t.json("DELETE", &revoke(&links[2]), Some(crew.tok(0)), &json!({})).await, "Delegate revoked successfully.");
    let revoked =
        note("Company Delegate Access Revoked", &format!("Your approval delegate access for {m} has been revoked."));
    assert_eq!(notes(&t.pool, crew.id(2), &id).await, [revoked]);
    for l in [&links[1], &links[2]] {
        assert_eq!(column(&t.pool, "company_admin_link", "status", l).await.as_deref(), Some("Revoked"));
        assert_eq!(column(&t.pool, "company_admin_link", "revoked_by_id", l).await, Some(owner.id.clone()));
        assert_eq!(fraction(&t.pool, "company_admin_link", "revoked_at", l).await, Some(0));
    }
    assert_whole_keys(&t.pool, &links[2]).await;
    let again = t.json("DELETE", &revoke(&links[2]), Some(crew.tok(0)), &json!({})).await;
    coded(&again, 404, "Accepted or pending delegate link not found.");
    done(
        &t.json("POST", &invite, Some(crew.tok(0)), &body(6)).await,
        "Delegate invited successfully. Awaiting their acceptance.",
    );
    done(
        &t.json("POST", &invite, Some(crew.tok(0)), &body(7)).await,
        "Delegate invited successfully. Awaiting their acceptance.",
    );
    coded(&t.json("POST", &invite, Some(crew.tok(0)), &body(2)).await, 429, full);
    sqlx::query("UPDATE company SET status = 'pending' WHERE id = ?").bind(&id).execute(&t.pool).await.unwrap();
    coded(&t.json("POST", &invite, Some(crew.tok(0)), &body(2)).await, 403, NO_OWN);
    let res = t.get(&format!("{C}/admin-link/invitations/"), Some(crew.tok(6))).await;
    assert_eq!(res.ok(), &json!([]), "invitations to a company that is not verified are not shown");
    crew.drop(&t.pool).await;
}
