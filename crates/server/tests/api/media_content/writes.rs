//! Create, edit and delete per show; field checks; interest group links.

use serde_json::{Value, json};

use super::{Crew, MC, audits, mark};
use crate::common::Res;

/// The note of a create that was not announced.
const NOTE: &str = " It was not announced to all users: that needs the Push Notifications permission.";

/// The record's interest group links: `(link id, ig id)` in link id order,
/// and its stored list of link ids.
async fn links(c: &Crew, id: &str) -> (Vec<(String, String)>, Option<Value>) {
    let rows = sqlx::query_as("SELECT id, ig_id FROM ig_media_content_link WHERE media_content_id = ? ORDER BY id")
        .bind(id)
        .fetch_all(c.pool())
        .await
        .unwrap();
    let list: Option<String> =
        sqlx::query_scalar("SELECT CAST(interest_groups AS CHAR) FROM media_content WHERE id = ?")
            .bind(id)
            .fetch_one(c.pool())
            .await
            .unwrap();
    (rows, list.map(|l| serde_json::from_str(&l).unwrap()))
}

/// Asserts DRF's "Invalid data." with these field errors.
#[track_caller]
fn invalid(res: &Res, fields: &Value) {
    res.assert_bad("Invalid data.");
    for (key, errors) in fields.as_object().unwrap() {
        assert_eq!(&res.json["message"][key], errors, "{key}: {}", res.json);
    }
}

#[tokio::test]
async fn every_show_creates_edits_and_deletes_with_an_audit_trail() {
    let Some(c) = Crew::start(&[], &[&["Associate"]]).await else { return };
    let m = mark();
    let shows = [
        ("office-hours", "Office Hours session", json!({"title": m, "date": "27/06/2031", "time": "10:30"})),
        (
            "salt-mango-tree",
            "Salt Mango Tree episode",
            json!({"topic": m, "campus": "CET", "date": "2031-06-27", "time": "10:30", "zone": "SOUTH"}),
        ),
        (
            "inspiration-station",
            "Inspiration Station episode",
            json!({"topic": m, "campus": "CET", "date": "2031-06-27", "time": "10:30:15"}),
        ),
        (
            "grab-your-superpowers",
            "Grab Your Superpowers session",
            json!({"title": m, "campus": "CET", "date": "2031-06-27", "time": "10:30", "performer": "Ann"}),
        ),
    ];
    for (slug, label, body) in shows {
        let res = c.json("POST", &format!("{slug}/"), Some(0), &body).await;
        let global = slug != "office-hours";
        let text = format!("{label} created successfully.{}", if global { NOTE } else { "" });
        assert_eq!(res.general(), Some(text.as_str()), "only the campus shows go to everyone (W4-MED-2)");
        let made = res.ok().clone();
        let id = made["id"].as_str().unwrap().to_owned();
        assert_eq!(made["date"], "2031-06-27");
        assert_eq!(made["status"], "upcoming");
        if slug == "salt-mango-tree" {
            assert_eq!(made["zone"], "SOUTH");
        }
        let (created_by, updated_by): (String, String) =
            sqlx::query_as("SELECT created_by, updated_by FROM media_content WHERE id = ?")
                .bind(&id)
                .fetch_one(c.pool())
                .await
                .unwrap();
        assert_eq!((created_by.as_str(), updated_by.as_str()), (c.id(0), c.id(0)));

        let title = if global && slug != "grab-your-superpowers" { "topic" } else { "title" };
        let res = c.json("PATCH", &format!("{slug}/{id}/"), Some(0), &json!({title: format!("{m} two")})).await;
        assert_eq!(res.general(), Some(format!("{label} updated.").as_str()));
        assert_eq!(res.ok()[title], format!("{m} two"));
        assert_eq!(res.ok()["time"], made["time"], "a patch keeps the fields it does not send");
        let res = c.json("DELETE", &format!("{slug}/{id}/"), Some(0), &json!({})).await;
        assert_eq!(res.general(), Some(format!("{label} deleted.").as_str()));
        c.t.get(&format!("{MC}/{slug}/{id}/"), None).await.assert_bad(&format!("{label} not found."));
        c.json("DELETE", &format!("{slug}/{id}/"), Some(0), &json!({}))
            .await
            .assert_bad(&format!("{label} not found."));
        let mut trail = audits(c.pool(), &id).await;
        trail.sort();
        let me = c.id(0).to_owned();
        let want = ["MEDIA_CONTENT_CREATE", "MEDIA_CONTENT_DELETE", "MEDIA_CONTENT_UPDATE"]
            .map(|a| (a.to_owned(), me.clone()));
        assert_eq!(trail, want, "one audit row per write (H-Q6)");
    }
    c.finish().await;
}

#[tokio::test]
async fn fields_are_checked_as_drf_checks_them() {
    let Some(c) = Crew::start(&[], &[&["Admins"]]).await else { return };
    let required = json!(["This field is required."]);
    invalid(
        &c.json("POST", "office-hours/", Some(0), &json!({})).await,
        &json!({"title": required, "date": required, "time": required}),
    );
    let res = c.json("POST", "salt-mango-tree/", Some(0), &json!({"topic": "x"})).await;
    invalid(&res, &json!({"campus": required, "date": required, "time": required}));
    let res = c.json("POST", "grab-your-superpowers/", Some(0), &json!({"title": "x", "zone": "NORTH", "id": 1})).await;
    invalid(&res, &json!({"zone": ["Unknown field."], "id": ["Unknown field."]}));
    assert!(res.json["message"].get("campus").is_none(), "unknown fields are reported alone");

    let res =
        c.json("POST", "office-hours/", Some(0), &json!({"title": "x", "date": "2031-06-27", "time": "25:00"})).await;
    invalid(
        &res,
        &json!({
            "date": ["Invalid date format. Expected DD/MM/YYYY (e.g. 27/06/2025)."],
            "time": ["Time has wrong format. Use one of these formats instead: hh:mm, hh:mm:ss."],
        }),
    );
    let bad = json!({"topic": "x", "campus": "C", "date": "27/06/2031", "time": "10:00", "zone": "EAST", "link": "ftp://a.example"});
    let res = c.json("POST", "inspiration-station/", Some(0), &bad).await;
    invalid(
        &res,
        &json!({
            "date": ["Date has wrong format. Use one of these formats instead: YYYY-MM-DD."],
            "zone": ["\"EAST\" is not a valid choice."],
            "link": ["Enter a valid URL."],
        }),
    );
    let long = json!({"title": "t".repeat(301), "date": "27/06/2031", "time": "10:00", "poster_thumbnail": true});
    let res = c.json("POST", "office-hours/", Some(0), &long).await;
    invalid(
        &res,
        &json!({
            "title": ["Ensure this field has no more than 300 characters."],
            "poster_thumbnail": ["Not a valid string."],
        }),
    );
    let res = c.json("POST", "salt-mango-tree/", Some(0), &json!(["topic"])).await;
    res.assert_bad("Invalid data.");
    let res = c.json("POST", "office-hours/", Some(0), &json!(["title"])).await;
    invalid(&res, &json!({"title": required}));
    c.finish().await;
}

#[tokio::test]
async fn office_hours_link_each_interest_group_once_in_one_write() {
    let Some(c) = Crew::start(&[], &[&["Associate"]]).await else { return };
    let m = mark();
    let (a, _) = c.ig(0, &format!("{m} A")).await;
    let (b, _) = c.ig(0, &format!("{m} B")).await;
    let body = json!({"title": m, "date": "27/06/2031", "time": "10:00", "interest_groups": [b, a, b]});
    let res = c.json("POST", "office-hours/", Some(0), &body).await;
    // No one leads these groups: tagged Office Hours need the Push
    // Notifications permission or a lead of every group (W4-MED-2).
    assert_eq!(res.general(), Some(format!("Office Hours session created successfully.{NOTE}").as_str()));
    let id = res.ok()["id"].as_str().unwrap().to_owned();
    assert_eq!(res.ok()["interest_groups"], json!([format!("{m} B"), format!("{m} A")]), "first-seen order (W4-MED-4)");
    let (rows, list) = links(&c, &id).await;
    let mut igs: Vec<&str> = rows.iter().map(|(_, ig)| ig.as_str()).collect();
    igs.sort_unstable();
    let mut want = vec![a.as_str(), b.as_str()];
    want.sort_unstable();
    assert_eq!(igs, want, "one link per group");
    let list = list.unwrap();
    assert_eq!(list.as_array().unwrap().len(), 2);
    for (link, _) in &rows {
        assert!(list.as_array().unwrap().contains(&json!(link)), "the list names the links");
    }

    let path = format!("office-hours/{id}/");
    let res = c.json("PATCH", &path, Some(0), &json!({"description": "kept"})).await;
    assert_eq!(res.ok()["interest_groups"].as_array().unwrap().len(), 2, "links stay unless sent");
    let res = c.json("PATCH", &path, Some(0), &json!({"interest_groups": [a]})).await;
    assert_eq!(res.ok()["interest_groups"], json!([format!("{m} A")]));
    let (rows, list) = links(&c, &id).await;
    assert_eq!(rows.iter().map(|(_, ig)| ig.as_str()).collect::<Vec<_>>(), [a.as_str()]);
    assert_eq!(list, Some(json!([rows[0].0])));
    let res = c.json("PATCH", &path, Some(0), &json!({"interest_groups": [a, "no-such-ig", "zz"]})).await;
    invalid(&res, &json!({"interest_groups": ["Unknown interest group id(s): no-such-ig, zz."]}));
    assert_eq!(links(&c, &id).await.0, rows, "a refused edit writes nothing");
    let res = c.json("PATCH", &path, Some(0), &json!({"interest_groups": null})).await;
    assert_eq!(res.ok()["interest_groups"], json!([]));
    assert_eq!(links(&c, &id).await, (vec![], Some(json!([]))));
    c.finish().await;
}
