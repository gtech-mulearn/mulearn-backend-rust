//! The public reads: order, sorts, search, the group filter, paging, one
//! partner, and the methods Django does not serve.

use serde_json::json;

use super::{OTHERS, P, expected, group, partner_named, same_list};
use crate::common::{TestApp, form_encode};

#[tokio::test]
async fn lists_in_order_and_filtered() {
    let Some(t) = TestApp::start().await else { return };
    same_list(&t, "", "TRUE", "p.name, p.id", &[]).await;
    same_list(&t, "sortBy=-name", "TRUE", "p.name DESC, p.id", &[]).await;
    same_list(&t, "sortBy=created_at", "TRUE", "p.created_at, p.id", &[]).await;
    same_list(&t, "sortBy=-created_at", "TRUE", "p.created_at DESC, p.id", &[]).await;
    same_list(&t, "sortBy=updated_at", "TRUE", "p.name, p.id", &[]).await;

    // Search ignores case and accents, as MySQL's collation does.
    let query = format!("search={}", form_encode("cafe"));
    same_list(&t, &query, "p.name LIKE ?", "p.name, p.id", &["%cafe%"]).await;
    let found = t.get(&format!("{P}/?{query}"), None).await;
    assert!(found.ok()["data"].as_array().unwrap().iter().any(|p| p["name"] == "Café Coders"), "{}", found.json);

    // One group's partners; an empty `ig_id` is no filter.
    let ai = group(&t.pool, "AI").await;
    let linked = "p.id IN (SELECT l.community_partner_id FROM ig_community_partner_link l WHERE l.ig_id = ?)";
    same_list(&t, &format!("ig_id={ai}"), linked, "p.name, p.id", &[&ai]).await;
    same_list(&t, &format!("ig_id=nope&ig_id={ai}"), linked, "p.name, p.id", &[&ai]).await;
    same_list(&t, "ig_id=", "TRUE", "p.name, p.id", &[]).await;
    let both = format!("{linked} AND p.name LIKE ?");
    same_list(&t, &format!("ig_id={ai}&search=o"), &both, "p.name, p.id", &[&ai, "%o%"]).await;

    // The second page of two: the seed's eight partners sort before the
    // other tests' rows. A bad token changes nothing on a read.
    let seed = expected(&t.pool, &format!("p.name NOT LIKE '{OTHERS}%'"), "p.name, p.id", &[]).await;
    let res = t.get(&format!("{P}/?perPage=2&pageIndex=2&sortBy=name"), Some("bad")).await;
    let body = res.ok();
    assert_eq!(body["data"], json!(seed[2..4]));
    assert!(body["pagination"]["count"].as_u64().unwrap() >= 8);
    assert_eq!((&body["pagination"]["isPrev"], &body["pagination"]["isNext"]), (&json!(true), &json!(true)));
}

#[tokio::test]
async fn one_partner_and_unknown_ids() {
    let Some(t) = TestApp::start().await else { return };
    let id = partner_named(&t.pool, "Kochi Makers").await;
    let res = t.get(&format!("{P}/{id}/"), None).await;
    assert_eq!(res.general(), Some("Community partner retrieved."));
    let want = expected(&t.pool, "p.id = ?", "p.id", &[&id]).await;
    assert_eq!(res.ok(), &want[0]);
    let keys: Vec<&str> = res.ok().as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "name",
            "logo_key",
            "description",
            "linkedin",
            "github",
            "website",
            "instagram",
            "interest_groups",
            "created_at",
            "updated_at"
        ]
    );
    assert_eq!(res.ok()["interest_groups"].as_array().unwrap().len(), 2);
    t.get(&format!("{P}/nope/"), None).await.assert_bad("Community partner not found.");

    for (method, path) in [
        ("PUT", format!("{P}/")),
        ("PATCH", format!("{P}/")),
        ("DELETE", format!("{P}/")),
        ("POST", format!("{P}/{id}/")),
        ("PUT", format!("{P}/{id}/")),
    ] {
        let res = t.json(method, &path, None, &json!({})).await;
        assert_eq!(
            (res.status.as_u16(), res.general()),
            (405, Some(format!("Method \"{method}\" not allowed.").as_str())),
            "{method} {path}"
        );
    }
}
