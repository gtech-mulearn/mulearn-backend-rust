//! Collaborators (`manage/{id}/collaborators/…`) and `my-invites/`: who is
//! invited, who answers (one rule for the people told and the people who
//! may answer, W4-EVT-14), and what each change logs and tells.

use serde_json::{Value, json};

use super::{E, Suite, audited, cleanup, event, group, holders, link, logged, lone_campus, notices, one};

const MARK: &str = "rs-w4-collab-";

/// The id of the invite in `res`'s `response`.
fn id_of(res: &Value) -> String {
    res["id"].as_str().unwrap().to_owned()
}

/// The ids of the invites listed.
fn ids(list: &Value) -> Vec<String> {
    list.as_array().unwrap().iter().map(id_of).collect()
}

/// One notification.
type Notice = (String, String, String, String);

/// `(user, type, title, description)` rows of one notification to each
/// user, sorted.
fn told(users: &[String], kind: &str, title: &str, text: &str) -> Vec<Notice> {
    let mut rows: Vec<Notice> =
        users.iter().map(|u| (u.clone(), kind.to_owned(), title.to_owned(), text.to_owned())).collect();
    rows.sort();
    rows
}

/// The notifications of one type about `ev`, sorted.
async fn of_type(s: &Suite, ev: &str, kind: &str) -> Vec<Notice> {
    let mut rows: Vec<Notice> = notices(&s.t.pool, ev).await.into_iter().filter(|n| n.1 == kind).collect();
    rows.sort();
    rows
}

/// The invites refused before anything is written.
async fn refused_invites<F, Fut>(post: &F, ig: &str, company: &str)
where
    F: Fn(Value) -> Fut,
    Fut: std::future::Future<Output = crate::common::Res>,
{
    let types = "Invalid entity_type. Must be one of: collab_ig, collab_campus, collab_campus_ig, collab_company";
    post(json!({"entity_type": "co_owner", "entity_id": ig})).await.assert_bad(types);
    post(json!({"entity_type": ["collab_ig"], "entity_id": ig})).await.assert_bad(types);
    post(json!({"entity_type": "collab_ig"})).await.assert_bad("entity_id is required.");
    let long = post(json!({"entity_type": "collab_ig", "entity_id": ig, "role_label": "x".repeat(101)})).await;
    assert_eq!(long.status.as_u16(), 400, "{}", long.json);
    assert_eq!(long.json["message"]["role_label"], json!(["Ensure this field has no more than 100 characters."]));
    post(json!({"entity_type": "collab_ig", "entity_id": uuid::Uuid::new_v4().to_string()}))
        .await
        .assert_bad("Interest Group not found.");
    post(json!({"entity_type": "collab_campus_ig", "entity_id": ig}))
        .await
        .assert_bad("Campus IG invites are only for campus events.");
    post(json!({"entity_type": "collab_company", "entity_id": ig})).await.assert_bad("Company not found.");
    post(json!({"entity_type": "collab_campus", "entity_id": company})).await.assert_bad("Campus not found.");
}

/// Invite `cid` of event `(ev, title)` is pending in the my-invites of
/// the `ltok` caller and in nobody else's.
async fn invited_only(s: &Suite, (cid, ev, title): (&str, &str, &str), ltok: &str, others: &[&String]) {
    let mine = s.t.get(&format!("{E}/my-invites/"), Some(ltok)).await;
    assert_eq!(mine.general(), Some("Pending invites retrieved."));
    let entry = mine.ok().as_array().unwrap().iter().find(|i| i["id"] == json!(cid)).cloned().expect("listed");
    assert_eq!(
        (&entry["event_id"], &entry["event_title"], &entry["event_cover_image"]),
        (&json!(ev), &json!(title), &Value::Null)
    );
    assert_eq!(entry["invite_status"], "pending");
    for tok in others {
        let list = s.t.get(&format!("{E}/my-invites/"), Some(tok.as_str())).await;
        assert!(!ids(list.ok()).contains(&cid.to_owned()));
    }
}

/// The answers refused before anything is written: callers who may not
/// answer, an overlong reason, and an unknown invite.
async fn refused_answers(s: &Suite, base: &str, cid: &str, ltok: &str, others: &[&String]) {
    for tok in others {
        s.t.json("POST", &format!("{base}{cid}/accept/"), Some(tok.as_str()), &json!({}))
            .await
            .assert_bad("You are not authorised to accept this invite.");
    }
    let reject = format!("{base}{cid}/reject/");
    let too_long = s.t.json("POST", &reject, Some(ltok), &json!({"reason": "r".repeat(501)})).await;
    assert_eq!(too_long.json["message"]["reason"], json!(["Ensure this field has no more than 500 characters."]));
    s.t.json("POST", &format!("{base}{}/accept/", uuid::Uuid::new_v4()), Some(ltok), &json!({}))
        .await
        .assert_bad("Collaborator invite not found.");
}

#[tokio::test]
async fn a_group_invite_is_answered_by_the_group_leads_alone() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let mark = format!("{MARK}ig-");
    cleanup(pool, &mark).await;
    let (owner, otok) = s.user(0).await;
    let (lead, ltok) = s.user(1).await;
    let (other, xtok) = s.user(2).await;
    let (admin, atok) = s.user(3).await;
    let (ig, ig_name, code) = group(pool, 0).await;
    s.give(&lead, &format!("{code} IGLead")).await;
    s.give(&admin, "Admins").await;
    let ev = event(pool, &mark, "Fest", &owner, &[]).await;
    let title = format!("{mark}Fest");
    let base = format!("{E}/manage/{ev}/collaborators/");

    let empty = s.t.get(&base, Some(&otok)).await;
    assert_eq!(empty.ok(), &json!([]));
    assert_eq!(empty.general(), Some("Collaborators retrieved."));
    s.t.get(&base, Some(&xtok)).await.assert_bad("Permission denied.");
    s.t.get(&format!("{E}/manage/{}/collaborators/", uuid::Uuid::new_v4()), Some(&otok))
        .await
        .assert_bad("Event not found.");

    let app = &s.t;
    let post = |body: Value| {
        let (base, otok) = (base.clone(), otok.clone());
        async move { app.json("POST", &base, Some(&otok), &body).await }
    };
    let company = one(pool, "SELECT id FROM organization WHERE org_type = 'Company' ORDER BY id LIMIT 1", &[]).await;
    refused_invites(&post, &ig, &company).await;
    assert!(logged(pool, &ev).await.is_empty(), "refusals log nothing");

    let res = post(json!({"entity_type": "collab_ig", "entity_id": ig, "role_label": "Co-host"})).await;
    assert_eq!(res.general(), Some("Collaborator invited."));
    let invite = res.ok().clone();
    let cid = id_of(&invite);
    assert_eq!(
        (&invite["entity_type"], &invite["entity_id"], &invite["role_label"], &invite["invite_status"]),
        (&json!("collab_ig"), &json!(ig), &json!("Co-host"), &json!("pending"))
    );
    assert_eq!((&invite["rejection_reason"], &invite["responded_at"]), (&Value::Null, &Value::Null));
    assert_eq!((&invite["entity_detail"]["id"], &invite["entity_detail"]["name"]), (&json!(ig), &json!(ig_name)));
    post(json!({"entity_type": "collab_ig", "entity_id": ig}))
        .await
        .assert_bad("This entity has already been invited.");
    assert_eq!(
        logged(pool, &ev).await,
        [json!({"action": "COLLABORATOR_INVITED",
                "details": {"entity_type": "collab_ig", "entity_id": ig, "name": ig_name, "role_label": "Co-host"}})]
    );
    assert_eq!(audited(pool, &cid).await, ["EVENT_UPDATE"]);
    let leads = holders(pool, &format!("{code} IGLead"), None).await;
    assert!(leads.contains(&lead.id), "{leads:?}");
    let text = format!("{ig_name} has been invited to collaborate on \"{title}\".");
    assert_eq!(
        of_type(&s, &ev, "EVENT_COLLAB_INVITED").await,
        told(&leads, "EVENT_COLLAB_INVITED", "Collaboration Invite", &text)
    );

    // The leads see it in my-invites; nobody else does, an Admin included.
    invited_only(&s, (&cid, &ev, &title), &ltok, &[&xtok, &atok, &otok]).await;

    refused_answers(&s, &base, &cid, &ltok, &[&xtok, &atok, &otok]).await;
    let (accept, reject) = (format!("{base}{cid}/accept/"), format!("{base}{cid}/reject/"));

    let res = s.t.json("POST", &accept, Some(&ltok), &json!({})).await;
    assert_eq!(res.general(), Some("Collaboration accepted."));
    let accepted = res.ok();
    assert_eq!((&accepted["id"], &accepted["invite_status"]), (&json!(cid), &json!("accepted")));
    assert!(accepted["responded_at"].is_string());
    s.t.json("POST", &accept, Some(&ltok), &json!({})).await.assert_bad("Invite is already accepted.");
    s.t.json("POST", &reject, Some(&ltok), &json!({})).await.assert_bad("Invite is already accepted.");
    let text = format!("{ig_name} accepted the collaboration invite for \"{title}\".");
    assert_eq!(
        of_type(&s, &ev, "EVENT_COLLAB_ACCEPTED").await,
        told(std::slice::from_ref(&owner.id), "EVENT_COLLAB_ACCEPTED", "Collaboration Accepted", &text)
    );
    assert_eq!(audited(pool, &cid).await, ["EVENT_UPDATE", "EVENT_UPDATE"]);
    let mine = s.t.get(&format!("{E}/my-invites/"), Some(&ltok)).await;
    assert!(!ids(mine.ok()).contains(&cid), "answered invites leave the list");
    let listed = s.t.get(&base, Some(&otok)).await;
    assert_eq!(ids(listed.ok()), std::slice::from_ref(&cid));
    assert_eq!(listed.ok()[0]["invite_status"], "accepted");

    s.t.json("DELETE", &format!("{base}{cid}/"), Some(&xtok), &json!({})).await.assert_bad("Permission denied.");
    s.t.json("DELETE", &format!("{base}{}/", uuid::Uuid::new_v4()), Some(&otok), &json!({}))
        .await
        .assert_bad("Collaborator not found.");
    let gone = s.t.json("DELETE", &format!("{base}{cid}/"), Some(&otok), &json!({})).await;
    assert_eq!((gone.ok(), gone.general()), (&json!({}), Some("Collaborator removed.")));
    assert_eq!(s.t.get(&base, Some(&otok)).await.ok(), &json!([]));
    let text = format!("{ig_name}'s collaboration on \"{title}\" has been removed.");
    assert_eq!(
        of_type(&s, &ev, "EVENT_COLLAB_REMOVED").await,
        told(&leads, "EVENT_COLLAB_REMOVED", "Collaboration Removed", &text)
    );
    let mut actions: Vec<Value> = logged(pool, &ev).await.iter().map(|l| l["action"].clone()).collect();
    actions.sort_by_key(Value::to_string);
    assert_eq!(actions, ["COLLABORATOR_ACCEPTED", "COLLABORATOR_INVITED", "COLLABORATOR_REMOVED"]);
    assert_eq!(audited(pool, &cid).await, ["EVENT_UPDATE", "EVENT_UPDATE", "EVENT_UPDATE"]);

    // An Admin manages every event's collaborators.
    assert_eq!(s.t.get(&base, Some(&atok)).await.ok(), &json!([]));

    cleanup(pool, &mark).await;
    s.take_all(&[&owner, &lead, &other, &admin]).await;
}

#[tokio::test]
async fn campus_and_campus_group_invites_are_answered_by_people_of_the_event_campus() {
    let Some(s) = Suite::start().await else { return };
    let pool = &s.t.pool;
    let mark = format!("{MARK}campus-");
    cleanup(pool, &mark).await;
    let (owner, otok) = s.user(4).await;
    let (campus_lead, ctok) = s.user(5).await;
    let (chapter_lead, gtok) = s.user(6).await;
    let (outsider, xtok) = s.user(7).await;
    let (college, college_title, college_type) = lone_campus(pool, 0).await;
    let (other_college, _, _) = lone_campus(pool, 1).await;
    let (ig, _, code) = group(pool, 1).await;
    s.give(&campus_lead, "Campus Lead").await;
    link(pool, &campus_lead, &college).await;
    s.give(&chapter_lead, &format!("{code} CampusIGLead")).await;
    link(pool, &chapter_lead, &college).await;
    // A chapter lead and a Campus Lead of another campus answer nothing.
    s.give(&outsider, &format!("{code} CampusIGLead")).await;
    s.give(&outsider, "Campus Lead").await;
    link(pool, &outsider, &other_college).await;
    let ev = event(pool, &mark, "Meet", &owner, &[("scope", "campus"), ("scope_org_id", &college)]).await;
    let title = format!("{mark}Meet");
    let base = format!("{E}/manage/{ev}/collaborators/");

    let campus =
        s.t.json("POST", &base, Some(&otok), &json!({"entity_type": "collab_campus", "entity_id": college})).await;
    let campus = campus.ok().clone();
    assert_eq!(campus["entity_detail"], json!({"id": college, "title": college_title, "org_type": college_type}));
    assert_eq!(campus["role_label"], "", "a missing label is stored blank");
    let chapter =
        s.t.json("POST", &base, Some(&otok), &json!({"entity_type": "collab_campus_ig", "entity_id": ig})).await;
    let chapter = chapter.ok().clone();
    assert_eq!(chapter["entity_detail"], json!({"campus_ig_id": ig}));
    let (campus_id, chapter_id) = (id_of(&campus), id_of(&chapter));
    s.t.json("POST", &base, Some(&otok), &json!({"entity_type": "collab_company", "entity_id": college}))
        .await
        .assert_bad("Company not found.");
    s.t.json("POST", &base, Some(&otok), &json!({"entity_type": "collab_campus", "entity_id": ig}))
        .await
        .assert_bad("Campus not found.");

    let invited = of_type(&s, &ev, "EVENT_COLLAB_INVITED").await;
    let chapter_text = format!("Campus-IG ({ig}) has been invited to collaborate on \"{title}\".");
    let campus_text = format!("{college_title} has been invited to collaborate on \"{title}\".");
    let mut want =
        told(std::slice::from_ref(&campus_lead.id), "EVENT_COLLAB_INVITED", "Collaboration Invite", &campus_text);
    want.extend(told(
        std::slice::from_ref(&chapter_lead.id),
        "EVENT_COLLAB_INVITED",
        "Collaboration Invite",
        &chapter_text,
    ));
    want.sort();
    assert_eq!(invited, want);

    let app = &s.t;
    let mine = |tok: String| async move { ids(app.get(&format!("{E}/my-invites/"), Some(&tok)).await.ok()) };
    assert!(mine(ctok.clone()).await.contains(&campus_id));
    assert!(!mine(ctok.clone()).await.contains(&chapter_id));
    assert!(mine(gtok.clone()).await.contains(&chapter_id));
    assert!(!mine(gtok.clone()).await.contains(&campus_id));
    let outside = mine(xtok.clone()).await;
    assert!(!outside.contains(&campus_id) && !outside.contains(&chapter_id));

    for (cid, tok) in [(&campus_id, &gtok), (&chapter_id, &ctok), (&campus_id, &xtok), (&chapter_id, &xtok)] {
        s.t.json("POST", &format!("{base}{cid}/reject/"), Some(tok), &json!({}))
            .await
            .assert_bad("You are not authorised to reject this invite.");
    }
    let res = s.t.json("POST", &format!("{base}{campus_id}/reject/"), Some(&ctok), &json!({"reason": "Exams"})).await;
    assert_eq!(res.general(), Some("Collaboration invite rejected."));
    assert_eq!((&res.ok()["invite_status"], &res.ok()["rejection_reason"]), (&json!("rejected"), &json!("Exams")));
    let res = s.t.form("POST", &format!("{base}{chapter_id}/reject/"), Some(&gtok), "").await;
    assert_eq!(res.ok()["rejection_reason"], "", "no reason is a blank one");
    s.t.json("POST", &format!("{base}{campus_id}/accept/"), Some(&ctok), &json!({}))
        .await
        .assert_bad("Invite is already rejected.");

    let rejected = of_type(&s, &ev, "EVENT_COLLAB_REJECTED").await;
    let first = format!("{college_title} declined the collaboration invite for \"{title}\". Reason: Exams");
    let second = format!("Campus-IG ({ig}) declined the collaboration invite for \"{title}\". Reason: ");
    let mut want = told(std::slice::from_ref(&owner.id), "EVENT_COLLAB_REJECTED", "Collaboration Rejected", &first);
    want.extend(told(std::slice::from_ref(&owner.id), "EVENT_COLLAB_REJECTED", "Collaboration Rejected", &second));
    want.sort();
    assert_eq!(rejected, want);
    let log = logged(pool, &ev).await;
    assert!(
        log.contains(&json!({"action": "COLLABORATOR_REJECTED",
               "details": {"entity_type": "collab_campus", "entity_id": college, "name": college_title, "reason": "Exams"}})),
        "{log:?}"
    );

    // A cancelled event's invites leave my-invites.
    let fresh = s.t.json("POST", &base, Some(&otok), &json!({"entity_type": "collab_ig", "entity_id": ig})).await;
    let fresh_id = id_of(fresh.ok());
    sqlx::query("UPDATE events SET status = 'cancelled' WHERE id = ?").bind(&ev).execute(pool).await.unwrap();
    s.give(&campus_lead, &format!("{code} IGLead")).await;
    assert!(!mine(ctok.clone()).await.contains(&fresh_id));

    cleanup(pool, &mark).await;
    s.take_all(&[&owner, &campus_lead, &chapter_lead, &outsider]).await;
}
