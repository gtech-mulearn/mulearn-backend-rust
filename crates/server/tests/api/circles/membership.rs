//! Membership: join requests and their answers, invitations (also through
//! `members/add/`) that only the invitee accepts, the caller's invitations
//! (one by id too), the lead's transfer, leaving and removal, with the
//! notifications each sends.

use serde_json::json;

use super::circle::refused;
use super::{World, empty};

/// The link `id`: `(lead, is_invited, accepted)`.
async fn link(w: &World, id: &str) -> (Option<bool>, Option<i8>, Option<bool>) {
    w.row("SELECT `lead`, is_invited, accepted FROM user_circle_link WHERE id = ?", id).await
}

/// User `i`'s links to `circle`: `(id, accepted)`, oldest first.
async fn links(w: &World, circle: &str, i: usize) -> Vec<(String, Option<bool>)> {
    sqlx::query_as(
        "SELECT id, accepted FROM user_circle_link WHERE circle_id = ? AND user_id = ? ORDER BY created_at, id",
    )
    .bind(circle)
    .bind(w.id(i))
    .fetch_all(w.pool())
    .await
    .unwrap()
}

fn note(kind: &str, title: &str, text: &str) -> (String, String, String) {
    (kind.to_owned(), title.to_owned(), text.to_owned())
}

#[tokio::test]
async fn a_join_request_is_answered_by_a_lead_and_may_be_made_again() {
    let Some(w) = World::start(3).await else { return };
    let c = w.circle(0, "RS join").await;
    let path = format!("join/{c}/");
    refused(&w.call("POST", &path, None, &empty()).await);
    w.call("POST", &path, Some(0), &empty()).await.assert_bad("You are the creator of this circle");
    let r = w.call("POST", &path, Some(1), &empty()).await;
    assert_eq!(r.general(), Some("Join request sent. Waiting for lead approval."));
    assert_eq!(r.ok(), &json!({}));
    w.call("POST", &path, Some(1), &empty()).await.assert_bad("Join request already sent. Waiting for lead approval.");
    assert_eq!(w.notes(0).await, vec![note("LC_JOIN_REQUEST", "New Join Request", "Throwaway wants to join RS join.")]);

    w.call("GET", &path, Some(1), &empty()).await.assert_bad("Only the circle lead or creator can view join requests");
    let r = w.call("GET", &path, Some(0), &empty()).await;
    assert_eq!(r.general(), Some("Pending join requests fetched successfully"));
    let rows = r.ok().as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let link_id = rows[0]["link_id"].as_str().unwrap().to_owned();
    let keys: Vec<&str> = rows[0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["link_id", "user_id", "full_name", "profile_pic", "muid", "requested_at"]);
    assert_eq!((rows[0]["user_id"].as_str(), rows[0]["muid"].as_str()), (Some(w.id(1)), Some(w.u[1].muid.as_str())));

    let patch = |i, body: serde_json::Value| {
        let (w, path) = (&w, path.clone());
        async move { w.call("PATCH", &path, Some(i), &body).await }
    };
    patch(1, json!({"link_id": link_id, "action": "accept"}))
        .await
        .assert_bad("Only the circle lead or creator can manage join requests");
    patch(0, json!({"action": "accept"})).await.assert_bad("link_id is required");
    patch(0, json!({"link_id": "nope", "action": "accept"})).await.assert_bad("Pending request not found");
    patch(0, json!({"link_id": link_id, "action": "yes"}))
        .await
        .assert_bad("Invalid action. Must be 'accept' or 'reject'");
    let r = patch(0, json!({"link_id": link_id, "action": "accept"})).await;
    assert_eq!(r.general(), Some("Join request accepted. User is now a member."));
    assert_eq!(link(&w, &link_id).await, (Some(false), Some(0), Some(true)));
    assert_eq!(
        w.notes(1).await,
        vec![note("LC_JOIN_APPROVED", "Join Request Approved!", "Your request to join RS join has been approved.")]
    );
    w.call("POST", &path, Some(1), &empty()).await.assert_bad("You are already a member of this circle");

    w.call("POST", &path, Some(2), &empty()).await.ok();
    let first = links(&w, &c, 2).await[0].0.clone();
    let r = patch(0, json!({"link_id": first, "action": "reject"})).await;
    assert_eq!(r.general(), Some("Join request rejected."));
    assert_eq!(
        w.notes(2).await,
        vec![note("LC_JOIN_REJECTED", "Join Request Rejected", "Your request to join RS join was not approved.")]
    );
    let r = w.call("POST", &path, Some(2), &empty()).await;
    assert_eq!(r.general(), Some("Join request sent. Waiting for lead approval."), "a refused user may ask again");
    let now = links(&w, &c, 2).await;
    assert_eq!(now.len(), 1, "the refused link is replaced");
    assert_eq!(now[0].1, None);
    assert_eq!(w.notes(0).await.len(), 3, "the leads hear of each request");
    w.finish().await;
}

#[tokio::test]
async fn invitations_wait_for_the_invitee_on_both_routes() {
    let Some(w) = World::start(5).await else { return };
    let c = w.circle(0, "RS invite").await;
    let (inv, add) = (format!("invite/{c}/"), format!("members/add/{c}/"));
    w.member(&c, 4, false).await;
    let muid = |i: usize| json!({"muid": w.u[i].muid});
    w.call("POST", &inv, Some(4), &muid(1)).await.assert_bad("Only the circle lead or creator can send invitations");
    w.call("POST", &add, Some(4), &muid(1)).await.assert_bad("Only the circle lead or creator can add members");
    let r = w.call("POST", &inv, Some(0), &json!({"muid": "nobody@mulearn"})).await;
    r.assert_bad("Invalid data");
    assert_eq!(r.response(), &json!({"muid": ["No user found with this muid."]}));
    w.call("POST", &add, Some(0), &json!({})).await.assert_bad("muid is required");

    let r = w.call("POST", &inv, Some(0), &json!({"muid": w.u[1].muid, "lead": true})).await;
    assert_eq!(r.general(), Some("Invitation sent successfully"));
    let one = links(&w, &c, 1).await[0].0.clone();
    assert_eq!(link(&w, &one).await, (Some(false), Some(1), None), "pending, and never a lead");
    assert_eq!(
        w.notes(1).await,
        vec![note("LC_INVITE", "Circle Invitation", "You have been invited to join RS invite.")]
    );
    w.call("POST", &inv, Some(0), &muid(1)).await.assert_bad("An invitation is already pending for this user");
    w.call("POST", &inv, Some(0), &muid(4)).await.assert_bad("User is already a member of this circle");
    let r = w.call("POST", &add, Some(0), &muid(2)).await;
    assert_eq!(r.general(), Some("Invitation sent successfully"), "members/add only invites");
    let two = links(&w, &c, 2).await[0].0.clone();
    assert_eq!(link(&w, &two).await.2, None);

    let r = w.call("GET", &format!("invite/sent/{c}/?status=pending"), Some(0), &empty()).await;
    assert_eq!(r.general(), Some("Sent invitations fetched successfully"));
    let mut sent: Vec<(&str, &str)> = r
        .ok()
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["user_id"].as_str().unwrap(), s["status"].as_str().unwrap()))
        .collect();
    sent.sort_unstable();
    let mut wanted = vec![(w.id(1), "pending"), (w.id(2), "pending")];
    wanted.sort_unstable();
    assert_eq!(sent, wanted);
    w.call("GET", &format!("invite/sent/{c}/"), Some(4), &empty())
        .await
        .assert_bad("Only the circle lead or creator can view sent invitations");

    let join = format!("join/{c}/");
    let r = w.call("PATCH", &join, Some(0), &json!({"link_id": one, "action": "accept"})).await;
    r.assert_bad("Only the invited user can accept an invitation");
    let r = w.call("PATCH", &join, Some(0), &json!({"link_id": two, "action": "reject"})).await;
    assert_eq!(r.general(), Some("Join request rejected."));
    assert_eq!(link(&w, &two).await.2, Some(false), "a lead may revoke an invitation");

    let r = w.call("GET", "invite/status/", Some(1), &empty()).await;
    assert_eq!(r.general(), Some("Invitations fetched successfully"));
    let mine = r.ok().as_array().unwrap().clone();
    assert_eq!(mine.len(), 1);
    let r = w.call("GET", &format!("invite/status/{one}/"), Some(1), &empty()).await;
    assert_eq!(r.general(), Some("Invitation fetched successfully"));
    assert_eq!(r.ok(), &mine[0], "one invitation, as the list shows it");
    assert_eq!(r.ok()["invited_by"]["user_id"], w.id(0));
    w.call("GET", &format!("invite/status/{one}/"), Some(2), &empty()).await.assert_bad("Invitation not found");
    w.call("POST", &format!("invite/status/{one}/"), Some(2), &json!({"action": "accept"}))
        .await
        .assert_bad("Invitation not found");
    let r = w.call("POST", &format!("invite/status/{one}/"), Some(1), &json!({"action": "maybe"})).await;
    r.assert_bad("Invalid action. Must be 'accept' or 'reject'");
    let r = w.call("POST", &format!("invite/status/{one}/"), Some(1), &json!({"action": "accept"})).await;
    assert_eq!(r.general(), Some("Invitation accepted successfully"));
    assert_eq!(link(&w, &one).await, (Some(false), Some(1), Some(true)));
    let r = w.call("POST", "invite/status/", Some(1), &json!({"link_id": one, "action": "reject"})).await;
    r.assert_bad("This invitation has already been responded to");
    w.call("POST", "invite/status/", Some(1), &json!({"action": "reject"})).await.assert_bad("link_id is required");

    w.call("POST", &format!("join/{c}/"), Some(3), &empty()).await.ok();
    let r = w.call("POST", &inv, Some(0), &muid(3)).await;
    r.assert_bad("This user has already asked to join. Answer their join request instead.");
    w.call("POST", &add, Some(0), &muid(2)).await.ok();
    let r = w.call("POST", &format!("join/{c}/"), Some(2), &empty()).await;
    assert_eq!(r.general(), Some("Invitation accepted. You have joined the circle."));
    w.finish().await;
}

#[tokio::test]
async fn the_lead_moves_by_transfer_and_members_leave_or_are_removed() {
    let Some(w) = World::start(4).await else { return };
    let c = w.circle(0, "RS lead").await;
    w.member(&c, 1, false).await;
    w.member(&c, 2, false).await;
    let tr = format!("transfer-lead/{c}/");
    let muid = |i: usize| json!({"muid": w.u[i].muid});
    w.call("POST", &tr, Some(1), &muid(2)).await.assert_bad("Only the circle lead or creator can transfer leadership");
    w.call("POST", &tr, Some(0), &muid(0)).await.assert_bad("You are already the lead");
    w.call("POST", &tr, Some(0), &muid(3)).await.assert_bad("Target user is not an accepted member of this circle");
    w.call("POST", &tr, Some(0), &json!({"muid": "nobody@mulearn"})).await.assert_bad("No user found with this muid");
    let r = w.call("POST", &tr, Some(0), &muid(1)).await;
    assert_eq!(r.general(), Some("Lead transferred successfully"));
    let leads: Vec<String> =
        sqlx::query_scalar("SELECT user_id FROM user_circle_link WHERE circle_id = ? AND `lead` = 1 AND accepted = 1")
            .bind(&c)
            .fetch_all(w.pool())
            .await
            .unwrap();
    assert_eq!(leads, vec![w.id(1).to_owned()], "one lead");
    w.call("POST", &tr, Some(0), &muid(1)).await.assert_bad("Target user is already the lead");

    let leave = format!("leave/{c}/");
    w.call("DELETE", &leave, Some(0), &empty())
        .await
        .assert_bad("The circle creator cannot leave. Delete the circle instead.");
    w.call("DELETE", &leave, Some(3), &empty()).await.assert_bad("You are not a member of this circle");
    w.call("DELETE", &leave, Some(1), &empty())
        .await
        .assert_bad("You are the lead. Transfer leadership before leaving.");
    let r = w.call("DELETE", &leave, Some(2), &empty()).await;
    assert_eq!(r.general(), Some("You have left the circle successfully"));
    assert_eq!(links(&w, &c, 2).await, []);
    assert_eq!(w.notes(1).await, vec![note("LC_MEMBER_LEFT", "Member Left Circle", "Throwaway has left RS lead.")]);

    w.member(&c, 2, false).await;
    let rm = format!("members/remove/{c}/");
    w.call("DELETE", &rm, Some(2), &muid(3)).await.assert_bad("Only the circle lead or creator can remove members");
    w.call("DELETE", &rm, Some(1), &muid(1))
        .await
        .assert_bad("You cannot remove yourself. Use the leave endpoint instead.");
    w.call("DELETE", &rm, Some(1), &muid(0)).await.assert_bad("The circle creator cannot be removed");
    w.call("DELETE", &rm, Some(1), &muid(3)).await.assert_bad("User is not a member of this circle");
    w.call("DELETE", &rm, Some(0), &muid(1)).await.assert_bad("Transfer leadership before removing the circle lead");
    let r = w.call("DELETE", &rm, Some(1), &muid(2)).await;
    assert_eq!(r.general(), Some("Member removed successfully"));
    assert_eq!(links(&w, &c, 2).await, []);
    let removed = w.notes(2).await;
    assert_eq!(removed, vec![note("LC_MEMBER_REMOVED", "Removed from Circle", "You have been removed from RS lead.")]);
    w.finish().await;
}

#[tokio::test]
async fn the_caller_lists_their_circles() {
    let Some(w) = World::start(2).await else { return };
    let a = w.circle(0, "RS mine a").await;
    let b = w.circle(0, "RS mine b").await;
    w.member(&a, 1, false).await;
    w.link(&b, 1, false, None, None).await;
    refused(&w.call("GET", "user-circles/", None, &empty()).await);
    let r = w.call("GET", "user-circles/", Some(1), &empty()).await;
    let rows = r.ok()["data"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "accepted links only");
    let keys: Vec<&str> = rows[0].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(keys, ["circle_id", "title", "ig", "org", "is_lead", "total_members", "joined_at"]);
    assert_eq!((rows[0]["circle_id"].as_str(), rows[0]["is_lead"].clone()), (Some(a.as_str()), json!(false)));
    assert_eq!(rows[0]["total_members"], 2);
    sqlx::query("UPDATE user_circle_link SET accepted_at = accepted_at - INTERVAL 1 HOUR WHERE circle_id = ?")
        .bind(&a)
        .execute(w.pool())
        .await
        .unwrap();
    let r = w.call("GET", "user-circles/", Some(0), &empty()).await;
    assert_eq!(r.ok()["pagination"]["count"], 2);
    assert_eq!(r.ok()["data"][0]["circle_id"], b.as_str(), "the latest joined first");
    w.finish().await;
}
