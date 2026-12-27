//! Who may write: the five roles of every `media_content.*` write action, nobody else.

use axum::http::StatusCode;
use serde_json::json;

use super::{Crew, MC, mark, send_parts};
use crate::common::Res;

/// The five roles, then a learner without any of them.
const ROLES: [&[&str]; 6] =
    [&["Admins"], &["Associate"], &["IG Lead"], &["Zonal Campus Lead"], &["District Campus Lead"], &["Student"]];

#[track_caller]
fn refused(res: &Res, code: u16) {
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    assert_eq!(res.json["statusCode"], code, "{}", res.json);
}

#[tokio::test]
async fn each_write_needs_one_of_the_five_roles() {
    let Some(c) = Crew::start(&[], &ROLES).await else { return };
    let m = mark();
    let body = |n: usize| json!({"title": format!("{m} {n}"), "date": "27/06/2031", "time": "10:00"});
    let stranger = ROLES.len() - 1;
    let role_text = "You do not have the required role to access this page.";

    // Anonymous and a bad token: 403 with 1000, before the body is read.
    for tok in [None, Some("not-a-token")] {
        let res = c.t.json("POST", &format!("{MC}/office-hours/"), tok, &body(9)).await;
        refused(&res, 1000);
        let res = c.t.get(&format!("{MC}/bulk/export/office_hours/"), tok).await;
        refused(&res, 1000);
    }
    let res = c.json("POST", "office-hours/", Some(stranger), &body(9)).await;
    refused(&res, 403);
    assert_eq!(res.general(), Some(role_text));
    refused(&c.t.get(&format!("{MC}/bulk/export/office_hours/"), c.tok(stranger)).await, 403);
    let csv = b"content_type,title,date,time\noffice_hours,x,27/06/2031,10:00\n";
    let parts = [("file", Some(("a.csv", "text/csv")), &csv[..])];
    refused(&send_parts(&c.t, "POST", "bulk/import/", c.tok(stranger), &parts).await, 403);

    for (who, roles) in ROLES.iter().enumerate().take(stranger) {
        let res = c.json("POST", "office-hours/", Some(who), &body(who)).await;
        let id = res.ok()["id"].as_str().unwrap().to_owned();
        assert_eq!(res.general(), Some("Office Hours session created successfully."), "{roles:?}");
        // Another writer may edit and delete it; a stranger may not.
        let path = format!("office-hours/{id}/");
        refused(&c.json("PATCH", &path, Some(stranger), &json!({"title": "no"})).await, 403);
        refused(&c.json("DELETE", &path, Some(stranger), &json!({})).await, 403);
        refused(&c.json("PATCH", &path, None, &json!({"title": "no"})).await, 1000);
        let editor = (who + 1) % stranger;
        let res = c.json("PATCH", &path, Some(editor), &json!({"title": format!("{m} edited")})).await;
        assert_eq!(res.ok()["title"], format!("{m} edited"));
        let res = c.json("DELETE", &path, Some(who), &json!({})).await;
        assert_eq!(res.general(), Some("Office Hours session deleted."));
        assert_eq!(res.ok(), &json!({}));
    }
    let res = c.t.get(&format!("{MC}/bulk/export/office_hours/"), c.tok(3)).await;
    assert_eq!(res.status, StatusCode::OK, "a Zonal Campus Lead exports");
    c.finish().await;
}
