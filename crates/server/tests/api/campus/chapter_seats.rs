//! A chapter's lead and co-lead seats: each move changes the chapter, the role links and one audit row in
//! one transaction, then sends the Discord update (owner default B-Q7, W3-CMP-7); a holder seated in another
//! chapter of the group keeps the title (W3-CMP-22); a delete or a deactivation empties both seats
//! (W3-CMP-5); a write waits for the caller's row and is refused once their account is gone.

use campus::chapters::write::{DELETED, UPDATED};
use platform::db::NO_USER;
use platform::permission::role;
use serde_json::{Value, json};

use super::World;
use super::staff_kit::{at, audits, campus, chapter, group, holders, in_order, staff};
use crate::common::{Fixture, TestApp, json_request};

/// The PATCH of `id` with `body`; its general message.
async fn patch(t: &TestApp, tok: &str, id: &str, body: Value) -> Value {
    let res = t.json("PATCH", &at(&format!("ig-chapters/{id}/")), Some(tok), &body).await;
    assert_eq!(res.status.as_u16(), 200, "{}", res.json);
    res.json["message"]["general"].clone()
}

/// The seats of chapter `id`.
async fn seats(t: &TestApp, id: &str) -> (Option<String>, Option<String>, bool) {
    sqlx::query_as("SELECT lead_id, co_lead_id, is_active FROM campus_ig_chapter WHERE id = ?")
        .bind(id)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

fn seat(title: &str, user: &Fixture) -> Value {
    json!({"role": title, "user_id": user.id})
}

#[tokio::test]
async fn a_lead_moves_with_its_role_its_audit_row_and_a_discord_update() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "sm").await;
    let college = campus(&w, "c", "W3ZDSM").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let ig = group(&w, &cl, "g", "W3ZD Seat Moves", "W3ZDSM1", "active").await;
    let (first, second) = (w.member("W3ZD First", &college).await, w.member("W3ZD Second", &college).await);
    let title = "W3ZDSM1 CampusIGLead";
    let id = chapter(&t, &tok, &college, &ig, Some(&first)).await;
    assert_eq!(holders(&t.pool, title).await, [first.id.as_str()]);
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>{title}<|=|>{}", first.id)).await;
    let execom: Vec<String> =
        sqlx::query_scalar("SELECT title FROM campus_execom_role WHERE title LIKE 'W3ZDSM1 %' ORDER BY title")
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(execom, ["W3ZDSM1 CampusIGCoLead", "W3ZDSM1 CampusIGLead"]);
    assert_eq!(patch(&t, &tok, &id, json!({"lead": second.muid})).await, json!([UPDATED]));
    assert_eq!(holders(&t.pool, title).await, [second.id.as_str()]);
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>delete<|=|>{title}<|=|>{}", first.id)).await;
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>{title}<|=|>{}", second.id)).await;
    patch(&t, &tok, &id, json!({"description": "Only this"})).await;
    assert_eq!(seats(&t, &id).await, (Some(second.id.clone()), None, true));
    patch(&t, &tok, &id, json!({"lead": null})).await;
    assert_eq!(holders(&t.pool, title).await, Vec::<String>::new());
    assert_eq!(seats(&t, &id).await, (None, None, true));
    assert_eq!(
        audits(&t.pool, &id).await,
        in_order(vec![
            ("CAMPUS_ROLE_GRANT".into(), Some(first.id.clone()), Value::Null, seat(title, &first)),
            ("CAMPUS_LEAD_TRANSFER".into(), Some(second.id.clone()), seat(title, &first), seat(title, &second)),
            ("CAMPUS_ROLE_REMOVE".into(), Some(second.id.clone()), seat(title, &second), Value::Null),
        ])
    );
    w.finish().await;
}

#[tokio::test]
async fn a_holder_seated_in_another_chapter_of_the_group_keeps_the_title() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "se").await;
    let (a, b) = (campus(&w, "a", "W3ZDSEA").await, campus(&w, "b", "W3ZDSEB").await);
    let (cl, tok_a) = staff(&mut w, "W3ZD Lead A", &a, role::CAMPUS_LEAD).await;
    let (_, tok_b) = staff(&mut w, "W3ZD Lead B", &b, role::LEAD_ENABLER).await;
    let ig = group(&w, &cl, "g", "W3ZD Seated Elsewhere", "W3ZDSE1", "active").await;
    let both = w.member("W3ZD Both", &a).await;
    w.link(&both, &b, true, w.ago(10)).await;
    let next = w.member("W3ZD Next", &a).await;
    let title = "W3ZDSE1 CampusIGLead";
    let in_a = chapter(&t, &tok_a, &a, &ig, Some(&both)).await;
    let in_b = chapter(&t, &tok_b, &b, &ig, Some(&both)).await;
    let links: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = ? AND r.title = ?",
    )
    .bind(&both.id)
    .bind(title)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(links, 1);
    patch(&t, &tok_a, &in_a, json!({"lead": next.muid})).await;
    let mut kept = vec![both.id.clone(), next.id.clone()];
    kept.sort();
    assert_eq!(holders(&t.pool, title).await, kept);
    let res = t.json("DELETE", &at(&format!("ig-chapters/{in_b}/")), Some(&tok_b), &json!({})).await;
    assert_eq!(res.json["message"]["general"], json!([DELETED]));
    assert_eq!(holders(&t.pool, title).await, [next.id.as_str()]);
    w.finish().await;
}

#[tokio::test]
async fn a_delete_or_a_deactivation_empties_both_seats() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "sd").await;
    let college = campus(&w, "c", "W3ZDSD").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let ig = group(&w, &cl, "g", "W3ZD Seats Deleted", "W3ZDSD1", "active").await;
    let (lead, co) = (w.member("W3ZD Lead", &college).await, w.member("W3ZD Co", &college).await);
    let co_title = "W3ZDSD1 CampusIGCoLead";
    let id = chapter(&t, &tok, &college, &ig, Some(&lead)).await;
    let seat_co = async |id: &str| {
        w.role(&co, co_title, super::Link::Held, w.ago(1)).await;
        sqlx::query("UPDATE campus_ig_chapter SET co_lead_id = ? WHERE id = ?")
            .bind(&co.id)
            .bind(id)
            .execute(&t.pool)
            .await
            .unwrap();
    };
    seat_co(&id).await;
    let res = t.json("DELETE", &at(&format!("ig-chapters/{id}/")), Some(&tok), &json!({})).await;
    assert_eq!(res.json["message"]["general"], json!([DELETED]));
    assert_eq!(seats(&t, &id).await, (None, None, false));
    assert_eq!(holders(&t.pool, co_title).await, Vec::<String>::new());
    assert_eq!(holders(&t.pool, "W3ZDSD1 CampusIGLead").await, Vec::<String>::new());
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>delete<|=|>{co_title}<|=|>{}", co.id)).await;
    let actions: Vec<(String, Option<String>)> = audits(&t.pool, &id).await.into_iter().map(|a| (a.0, a.1)).collect();
    let mut want = vec![
        ("CAMPUS_ROLE_GRANT".to_owned(), Some(lead.id.clone())),
        ("CAMPUS_ROLE_REMOVE".to_owned(), Some(lead.id.clone())),
        ("CAMPUS_ROLE_REMOVE".to_owned(), Some(co.id.clone())),
    ];
    want.sort();
    assert_eq!(actions, want);
    let again = chapter(&t, &tok, &college, &ig, Some(&lead)).await;
    assert_eq!(again, id);
    seat_co(&id).await;
    patch(&t, &tok, &id, json!({"is_active": false, "lead": co.muid})).await;
    assert_eq!(seats(&t, &id).await, (None, None, false));
    assert_eq!(holders(&t.pool, co_title).await, Vec::<String>::new());
    w.finish().await;
}

#[tokio::test]
async fn a_write_waits_for_the_callers_row_and_is_refused_once_it_is_gone() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "sl").await;
    let college = campus(&w, "c", "W3ZDSL").await;
    let (cl, tok) = staff(&mut w, "W3ZD Campus Lead", &college, role::CAMPUS_LEAD).await;
    let ig = group(&w, &cl, "g", "W3ZD Seats Locked", "W3ZDSL1", "active").await;
    let id = chapter(&t, &tok, &college, &ig, None).await;
    let item = at(&format!("ig-chapters/{id}/"));
    for (method, path, body) in [
        ("POST", at("ig-chapters/"), json!({"ig": ig})),
        ("PATCH", item.clone(), json!({"description": "x"})),
        ("DELETE", item.clone(), json!({})),
    ] {
        let res = t.behind_user_lock(&cl.id, true, json_request(method, &path, Some(&tok), &body)).await;
        res.assert_bad(NO_USER);
    }
    assert_eq!(seats(&t, &id).await, (None, None, true));
    w.finish().await;
}
