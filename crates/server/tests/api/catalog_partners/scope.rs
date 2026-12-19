//! Per-IG leads (ADR 0032): a "{code} IGLead" writes partners linked only to
//! groups they lead, and to at least one; deleting a partner shared with
//! other groups takes it off their groups only; an IG's campus lead writes
//! none.

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::json;

use super::{P, cleanup, group, links, partner_named};
use crate::common::{PLAIN, TestApp, admin, grant, pick, reset, token};

/// The refusal outside a lead's groups.
const OUTSIDE: &str =
    "You can change only partners linked to interest groups you lead. Ask an Admin to make this change.";

#[tokio::test]
async fn per_ig_leads_write_inside_their_groups() {
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mark = "w1-cp-s-";
    cleanup(pool, mark).await;
    let (lead, campus) = (pick(pool, PLAIN, 330).await, pick(pool, PLAIN, 331).await);
    reset(pool, &lead).await;
    reset(pool, &campus).await;
    grant(pool, &lead, "IOT IGLead", true, true).await;
    grant(pool, &lead, "MOB IGLead", true, true).await;
    grant(pool, &campus, "IOT CampusIGLead", true, true).await;
    let (tok, campus_tok, admin_tok) = (token(&lead), token(&campus), token(&admin(pool).await));
    let (iot, mob, pm) = (group(pool, "IOT").await, group(pool, "MOB").await, group(pool, "PM").await);
    let create = |name: &str, groups: serde_json::Value| {
        let (t, tok) = (&t, &tok);
        let body =
            if groups.is_null() { json!({"name": name}) } else { json!({"name": name, "interest_groups": groups}) };
        async move { t.json("POST", &format!("{P}/"), Some(tok), &body).await }
    };

    // Creates: inside the groups they lead, linked to at least one.
    let own = format!("{mark}iot");
    create(&own, json!([iot])).await.ok();
    create(&format!("{mark}both"), json!([iot, mob])).await.ok();
    for groups in [json!([iot, pm]), json!([]), json!(null)] {
        create(&format!("{mark}no"), groups).await.assert_bad(OUTSIDE);
    }
    assert!(
        sqlx::query("SELECT 1 FROM community_partner WHERE name = ?")
            .bind(format!("{mark}no"))
            .fetch_optional(pool)
            .await
            .unwrap()
            .is_none()
    );

    // Edits of their own: other fields, and moves between their groups.
    let id = partner_named(pool, &own).await;
    let path = format!("{P}/{id}/");
    t.json("PATCH", &path, Some(&tok), &json!({"description": "kept"})).await.ok();
    t.json("PATCH", &path, Some(&tok), &json!({"interest_groups": [mob]})).await.ok();
    assert_eq!(links(pool, &id).await, std::slice::from_ref(&mob));
    for groups in [json!([mob, pm]), json!([]), json!(null)] {
        t.json("PATCH", &path, Some(&tok), &json!({"interest_groups": groups})).await.assert_bad(OUTSIDE);
    }
    assert_eq!(links(pool, &id).await, std::slice::from_ref(&mob), "a refused edit changes nothing");

    // A partner shared with a group they do not lead: refused before the body is read.
    let shared = format!("{mark}shared");
    t.json("POST", &format!("{P}/"), Some(&admin_tok), &json!({"name": shared, "interest_groups": [iot, pm]}))
        .await
        .ok();
    let shared_path = format!("{P}/{}/", partner_named(pool, &shared).await);
    t.json("PATCH", &shared_path, Some(&tok), &json!({"name": format!("{mark}x")})).await.assert_bad(OUTSIDE);
    t.json("PATCH", &shared_path, Some(&tok), &json!({"name": null})).await.assert_bad(OUTSIDE);
    // Deleting it takes it off the groups they lead only: the partner and its other links stay.
    let shared_id = partner_named(pool, &shared).await;
    let res = t.json("DELETE", &shared_path, Some(&tok), &json!({})).await;
    assert_eq!((res.general(), res.ok()), (Some("Community partner removed from your interest groups."), &json!({})));
    assert_eq!(links(pool, &shared_id).await, std::slice::from_ref(&pm));
    assert_eq!(t.get(&shared_path, None).await.ok()["name"], shared.as_str());
    // Now on none of their groups: a second delete is refused and changes nothing.
    t.json("DELETE", &shared_path, Some(&tok), &json!({})).await.assert_bad(OUTSIDE);
    assert_eq!(links(pool, &shared_id).await, std::slice::from_ref(&pm));

    // Their own partner they may delete; an IG's campus lead may write none.
    t.json("DELETE", &path, Some(&tok), &json!({})).await.ok();
    for (method, path) in [("POST", format!("{P}/")), ("PATCH", shared_path.clone()), ("DELETE", shared_path)] {
        let res = t
            .json(method, &path, Some(&campus_tok), &json!({"name": format!("{mark}c"), "interest_groups": [iot]}))
            .await;
        assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(ROLE_REQUIRED_MESSAGE)));
    }

    reset(pool, &lead).await;
    reset(pool, &campus).await;
    cleanup(pool, mark).await;
}
