//! Circles: create (with its karma and campus announcement), the
//! catalogue, the detail on its three paths, edit, delete (karma back,
//! audit row), the public roster and the 405 combos.

use axum::http::StatusCode;
use serde_json::json;

use super::{World, empty};
use crate::common::Res;

const REQ: &str = "This field is required.";
const NOT_VERIFIED: &str = "You can only place a circle in an organization you are a verified member of.";

/// The answer to a login-only route without a token.
#[track_caller]
pub fn refused(res: &Res) {
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    assert_eq!(res.json["statusCode"], 1000);
}

#[tokio::test]
async fn create_checks_the_body_the_org_and_the_ig() {
    let Some(w) = World::start(2).await else { return };
    refused(&w.call("POST", "create/", None, &empty()).await);
    let r = w.call("POST", "create/", Some(0), &empty()).await;
    r.assert_bad("Learning Circle creation failed");
    assert_eq!(r.response(), &json!({"ig": [REQ], "org": [REQ], "title": [REQ], "description": [REQ]}));

    w.org_link(1, &w.org, false).await;
    let body = json!({"ig": w.ig, "org": w.org, "title": "T", "description": "D"});
    let r = w.call("POST", "create/", Some(1), &body).await;
    r.assert_bad("Learning Circle creation failed");
    assert_eq!(r.response(), &json!({"org": [NOT_VERIFIED]}), "an unverified link is not enough");

    let inactive: String =
        sqlx::query_scalar("SELECT id FROM interest_group WHERE status <> 'active' ORDER BY id LIMIT 1")
            .fetch_one(w.pool())
            .await
            .unwrap();
    let bad = json!({"ig": inactive, "org": "nope", "title": "x".repeat(101), "description": "y".repeat(1001)});
    let r = w.call("POST", "create/", Some(0), &bad).await;
    assert_eq!(
        r.response(),
        &json!({
            "ig": [format!("Invalid pk \"{inactive}\" - object does not exist.")],
            "org": ["Invalid pk \"nope\" - object does not exist."],
            "title": ["Ensure this field has no more than 100 characters."],
            "description": ["Ensure this field has no more than 1000 characters."],
        })
    );
    assert_eq!(w.karma(0, "#lc-meet-create").await, (0, 0));

    let mut made = Vec::new();
    for path in ["create/", "list/"] {
        let body = json!({"ig": w.ig, "org": w.org, "title": format!("RS {path}"), "description": "D"});
        let r = w.call("POST", path, Some(0), &body).await;
        assert_eq!(r.general(), Some("Learning Circle created successfully"));
        let id = r.ok()["circle_id"].as_str().unwrap().to_owned();
        assert_eq!(r.ok().as_object().unwrap().len(), 1);
        made.push(id);
    }
    for id in &made {
        let (lead, accepted): (Option<bool>, Option<bool>) =
            w.row("SELECT `lead`, accepted FROM user_circle_link WHERE circle_id = ?", id).await;
        assert_eq!((lead, accepted), (Some(true), Some(true)), "the creator leads");
    }
    assert_eq!(w.karma(0, "#lc-meet-create").await, (2, 2), "+1 per circle");
    assert_eq!(w.wallet(0).await, 2);
    let sent: Vec<(String, String, Option<String>, String, String)> = sqlx::query_as(
        "SELECT title, description, url, target_type, target_id FROM broadcast_notification
         WHERE created_by = ? ORDER BY description",
    )
    .bind(w.id(0))
    .fetch_all(w.pool())
    .await
    .unwrap();
    let announce = |t: &str| {
        (
            "New Learning Circle Created".to_owned(),
            format!("A new Learning Circle \"RS {t}\" has been formed in your campus!"),
            Some("/dashboard/learning-circle/".to_owned()),
            "campus".to_owned(),
            w.org.clone(),
        )
    };
    assert_eq!(sent, vec![announce("create/"), announce("list/")]);
    w.finish().await;
}

#[tokio::test]
async fn the_detail_answers_on_three_paths_and_masks_the_next_meeting() {
    let Some(w) = World::start(3).await else { return };
    let c = w.circle(0, "RS detail").await;
    w.member(&c, 1, false).await;
    let ig: String = w.one("SELECT name FROM interest_group WHERE id = ?", &w.ig).await;
    let expected = json!({
        "id": c, "ig": ig, "title": "RS detail", "description": "A circle", "org": "RS LC Org",
        "created_by": {"id": w.id(0), "full_name": "Throwaway", "profile_pic": null, "muid": w.u[0].muid},
        "total_members": 2, "rank": 0, "total_karma": 0, "next_meetup": null,
    });
    for path in ["info", "edit", "delete"] {
        let r = w.call("GET", &format!("{path}/{c}/"), Some(2), &empty()).await;
        assert_eq!(r.general(), Some("Learning Circle fetched successfully"));
        assert_eq!(r.ok(), &expected, "GET {path}/");
    }
    refused(&w.call("GET", &format!("info/{c}/"), None, &empty()).await);
    w.call("GET", "info/nope/", Some(2), &empty()).await.assert_bad("Learning Circle not found");

    w.meeting(&c, 0, -10, 2).await;
    let next = |i| {
        let w = &w;
        let c = c.clone();
        async move { w.call("GET", &format!("info/{c}/"), Some(i), &empty()).await.ok()["next_meetup"].clone() }
    };
    let stranger = next(2).await;
    assert_eq!(stranger["is_scheduled"], true);
    assert_eq!(stranger["created_by"], "Throwaway");
    assert_eq!((stranger["meet_link"].clone(), stranger["meet_code"].clone()), (json!(null), json!(null)));
    let member = next(1).await;
    assert_eq!((member["meet_link"].clone(), member["meet_code"].clone()), (json!("https://meet.test/x"), json!(null)));
    assert_eq!(next(0).await["meet_code"], "AB12CD", "the meeting's creator sees the code");
    w.finish().await;
}

#[tokio::test]
async fn the_catalogue_shows_status_and_members_on_both_paths() {
    let Some(w) = World::start(3).await else { return };
    let c = w.circle(0, "RS catalogue zq").await;
    w.member(&c, 1, false).await;
    for path in ["list", "create"] {
        let r = w.call("GET", &format!("{path}/?search=catalogue%20zq"), Some(1), &empty()).await;
        let row = &r.ok()["data"][0];
        assert_eq!(r.ok()["pagination"]["count"], 1, "{}", r.json);
        assert_eq!(row["id"], c.as_str());
        assert_eq!((row["is_joined"].clone(), row["is_creator"].clone()), (json!(true), json!(false)));
        assert_eq!(row["status"], "joined");
        assert_eq!(row["total_members"], 2);
        let ids: Vec<&str> = row["member_info"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec![w.id(0), w.id(1)], "the lead first");
    }
    let r = w.call("GET", "list/?search=catalogue%20zq&status=not_joined", Some(2), &empty()).await;
    assert_eq!(r.ok()["data"][0]["status"], "not_joined");
    let r = w.call("GET", "list/?search=catalogue%20zq&status=joined", Some(2), &empty()).await;
    assert_eq!(r.ok()["pagination"]["count"], 0, "the status filters");
    w.link(&c, 2, false, None, None).await;
    let r = w.call("GET", "list/?search=catalogue%20zq&status=pending", Some(2), &empty()).await;
    assert_eq!(r.ok()["data"][0]["status"], "pending");
    w.finish().await;
}

#[tokio::test]
async fn edit_and_delete_belong_to_the_creator_and_delete_takes_the_karma_back() {
    let Some(w) = World::start(2).await else { return };
    let lc = w.circle(0, "RS edit").await;
    w.member(&lc, 1, true).await;
    let r = w.call("PUT", &format!("edit/{lc}/"), Some(1), &json!({"title": "No"})).await;
    r.assert_bad("You do not have permission to edit this Learning Circle");
    for (path, title) in [("edit", "E1"), ("info", "E2"), ("delete", "E3")] {
        let r = w.call("PUT", &format!("{path}/{lc}/"), Some(0), &json!({"title": title})).await;
        assert_eq!(r.general(), Some("Learning Circle updated successfully"));
        assert_eq!(r.ok(), &json!({}));
        let (t, d): (String, String) = w.row("SELECT title, description FROM learning_circle WHERE id = ?", &lc).await;
        assert_eq!((t.as_str(), d.as_str()), (title, "A circle"), "PUT {path}/ changes only the title");
    }
    let r = w.call("PUT", &format!("edit/{lc}/"), Some(0), &json!({"title": ""})).await;
    r.assert_bad("Learning Circle update failed");
    assert_eq!(r.response(), &json!({"title": ["This field may not be blank."]}));

    w.call("DELETE", &format!("delete/{lc}/"), Some(1), &empty())
        .await
        .assert_bad("You do not have permission to delete this Learning Circle");
    for path in ["delete", "info", "edit"] {
        let body = json!({"ig": w.ig, "org": w.org, "title": format!("RS del {path}"), "description": "D"});
        let id = w.call("POST", "create/", Some(0), &body).await.ok()["circle_id"].as_str().unwrap().to_owned();
        assert_eq!(w.karma(0, "#lc-meet-create").await, (1, 1));
        let r = w.call("DELETE", &format!("{path}/{id}/"), Some(0), &empty()).await;
        assert_eq!(r.general(), Some("Learning Circle deleted successfully"), "DELETE {path}/");
        assert_eq!(w.karma(0, "#lc-meet-create").await, (0, 0), "the creation karma goes back");
        assert_eq!(w.wallet(0).await, 0);
        let gone: i64 = w.one("SELECT COUNT(*) FROM learning_circle WHERE id = ?", &id).await;
        assert_eq!(gone, 0);
        let audit: (String, String, Option<String>) = w
            .row(
                "SELECT action_type, entity_name, JSON_UNQUOTE(JSON_EXTRACT(old_data, '$.title'))
                 FROM system_action_log WHERE entity_id = ?",
                &id,
            )
            .await;
        assert_eq!(audit, ("CIRCLE_DELETE".into(), "learning_circle".into(), Some(format!("RS del {path}"))));
    }
    w.call("DELETE", "delete/nope/", Some(0), &empty()).await.assert_bad("Learning Circle not found");
    w.finish().await;
}

#[tokio::test]
async fn the_roster_is_public_with_the_owner_first() {
    let Some(w) = World::start(3).await else { return };
    let c = w.circle(0, "RS roster").await;
    w.member(&c, 1, true).await;
    w.link(&c, 2, false, None, None).await;
    let r = w.call("GET", &format!("members/{c}/"), None, &empty()).await;
    assert_eq!(r.general(), Some("Learning Circle member details fetched successfully"));
    let body = r.ok();
    assert_eq!(
        body["owner"],
        json!({"id": w.id(0), "full_name": "Throwaway", "profile_pic": null, "muid": w.u[0].muid})
    );
    let members: Vec<(&str, bool)> = body["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["id"].as_str().unwrap(), m["is_leader"].as_bool().unwrap()))
        .collect();
    assert_eq!(members, vec![(w.id(0), true), (w.id(1), true)], "accepted members only, the earliest lead owns");
    assert_eq!(body["members"][0]["ig_karma"], 0);
    w.call("GET", "members/nope/", None, &empty()).await.assert_bad("Learning Circle not found");
    w.finish().await;
}

#[tokio::test]
async fn the_always_failing_combos_answer_405() {
    let Some(w) = World::start(1).await else { return };
    let c = w.circle(0, "RS 405").await;
    let combos = [
        ("PUT", "create/".to_owned()),
        ("DELETE", "create/".to_owned()),
        ("PUT", "list/".to_owned()),
        ("DELETE", "list/".to_owned()),
        ("POST", format!("info/{c}/")),
        ("POST", format!("edit/{c}/")),
        ("POST", format!("delete/{c}/")),
        ("PUT", format!("meeting/create/{c}/")),
        ("DELETE", format!("meeting/create/{c}/")),
        ("POST", "meeting/edit/m1/".to_owned()),
        ("POST", "meeting/delete/m1/".to_owned()),
    ];
    for (method, path) in combos {
        let r = w.call(method, &path, Some(0), &empty()).await;
        assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED, "{method} {path}");
        assert_eq!(r.json["statusCode"], 405);
    }
    w.finish().await;
}
