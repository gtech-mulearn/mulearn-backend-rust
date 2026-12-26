//! Dynamic management lists: one row per type holding a grant, searched,
//! sorted and paged as Django's `get_paginated_queryset` does, each with
//! its grants (loaded for the whole page at once, in title or name order).
//! Other tests may hold grants of the same types, so each check keeps the
//! grants this test made.

use serde_json::{Value, json};

use super::Staff;

const BASE: &str = "/api/v1/dashboard/dynamic-management";

/// The types of a list answer, in order.
fn types(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|row| row["type"].as_str().unwrap().to_owned()).collect()
}

/// The members of type `kind` in a list answer whose `field` starts with
/// `prefix`.
fn members(res: &Value, kind: &str, key: &str, field: &str, prefix: &str) -> Vec<Value> {
    let row = res["data"].as_array().unwrap().iter().find(|row| row["type"] == kind).unwrap();
    row[key].as_array().unwrap().iter().filter(|m| m[field].as_str().unwrap().starts_with(prefix)).cloned().collect()
}

async fn grant(s: &Staff, table: &str, field: &str, kind: &str, target: &str) -> String {
    let res = s.send("POST", &format!("{BASE}/{table}/"), &json!({"type": kind, field: target})).await;
    res.ok();
    let (sql, column) = if table == "dynamic-role" {
        ("SELECT id FROM dynamic_role WHERE type = ? AND role = ?", target.to_owned())
    } else {
        (
            "SELECT d.id FROM dynamic_user d JOIN `user` u ON u.id = d.user_id WHERE d.type = ? AND u.muid = ?",
            target.to_owned(),
        )
    };
    sqlx::query_scalar(sql).bind(kind).bind(column).fetch_one(s.pool()).await.unwrap()
}

#[tokio::test]
async fn the_role_list_groups_grants_by_type_searched_sorted_and_paged() {
    let Some(s) = Staff::start().await else { return };
    let prefix = format!("rs-adm-l-{}", &s.admin.id[..8]);
    let b = s.role(&format!("{prefix}-b")).await;
    let a = s.role(&format!("{prefix}-a")).await;
    let c = s.role(&format!("{prefix}-c")).await;
    let gb = grant(&s, "dynamic-role", "role", "Dynamic Type", &b).await;
    let ga = grant(&s, "dynamic-role", "role", "Dynamic Type", &a).await;
    let gc = grant(&s, "dynamic-role", "role", "Manage Locations", &c).await;

    let list = |query: &str| {
        let path = format!("{BASE}/dynamic-role/?search={prefix}{query}");
        let s = &s;
        async move { s.get(&path).await.ok().clone() }
    };
    let res = list("").await;
    assert_eq!(types(&res), ["Dynamic Type", "Manage Locations"]);
    assert_eq!(res["pagination"]["count"], 2);
    assert_eq!(res["data"][0].as_object().unwrap().keys().collect::<Vec<_>>(), ["type", "roles"]);
    assert_eq!(
        members(&res, "Dynamic Type", "roles", "role", &prefix),
        [json!({"id": ga, "role": format!("{prefix}-a")}), json!({"id": gb, "role": format!("{prefix}-b")})]
    );
    assert_eq!(
        members(&res, "Manage Locations", "roles", "role", &prefix),
        [json!({"id": gc, "role": format!("{prefix}-c")})]
    );

    assert_eq!(types(&list("&sortBy=-type").await), ["Manage Locations", "Dynamic Type"]);
    assert_eq!(types(&list("&sortBy=role").await), ["Dynamic Type", "Manage Locations"]);
    assert_eq!(types(&list("&sortBy=-role").await), ["Manage Locations", "Dynamic Type"]);
    assert_eq!(types(&list("&sortBy=created_at").await), ["Dynamic Type", "Manage Locations"]);
    let page = list("&perPage=1&pageIndex=2").await;
    assert_eq!(types(&page), ["Manage Locations"]);
    assert_eq!((page["pagination"]["count"].clone(), page["pagination"]["isPrev"].clone()), (json!(2), json!(true)));
    // A type is listed when any of its roles matches; its roles are not
    // filtered (others of the type may hold it too).
    let only_b = s.get(&format!("{BASE}/dynamic-role/?search={prefix}-b")).await.ok().clone();
    assert_eq!(types(&only_b), ["Dynamic Type"]);
    assert_eq!(members(&only_b, "Dynamic Type", "roles", "role", &prefix).len(), 2);
    s.finish().await;
}

#[tokio::test]
async fn the_user_list_filters_by_type_and_keeps_suspended_accounts() {
    let Some(mut s) = Staff::start().await else { return };
    let prefix = format!("rs-adm-ul-{}", &s.admin.id[..8]);
    let b = s.user("ulb", &format!("{prefix}-b"), None).await;
    let a = s.user("ula", &format!("{prefix}-a"), None).await;
    let c = s.user("ulc", &format!("{prefix}-c"), None).await;
    let gb = grant(&s, "dynamic-user", "user", "Manage Locations", &b.muid).await;
    let ga = grant(&s, "dynamic-user", "user", "Manage Locations", &a.muid).await;
    let gc = grant(&s, "dynamic-user", "user", "Manage Locations", &c.muid).await;
    grant(&s, "dynamic-user", "user", "Dynamic Type", &a.muid).await;
    crate::common::suspended(s.pool(), &c.id, true).await;

    let res = s.get(&format!("{BASE}/dynamic-user/?search={prefix}")).await.ok().clone();
    assert_eq!(types(&res), ["Dynamic Type", "Manage Locations"]);
    let email = |u: &crate::common::Fixture| u.muid.replace("@mulearn", "@example.com");
    let member = |g: &str, u: &crate::common::Fixture, name: &str| json!({"dynamic_user_id": g, "user_id": u.id, "full_name": format!("{prefix}-{name}"), "muid": u.muid, "email": email(u)});
    assert_eq!(
        members(&res, "Manage Locations", "users", "full_name", &prefix),
        [member(&ga, &a, "a"), member(&gb, &b, "b"), member(&gc, &c, "c")]
    );

    let one = s.get(&format!("{BASE}/dynamic-user/?search={prefix}&type=Dynamic%20Type")).await.ok().clone();
    assert_eq!(types(&one), ["Dynamic Type"]);
    assert_eq!(one["pagination"]["count"], 1);
    let none = s.get(&format!("{BASE}/dynamic-user/?search={prefix}&type=Campus")).await.ok().clone();
    assert_eq!(none["data"], json!([]));
    // Both types' first name is "-a": the type breaks the tie.
    let desc = s.get(&format!("{BASE}/dynamic-user/?search={prefix}&sortBy=-user")).await.ok().clone();
    assert_eq!(types(&desc), ["Manage Locations", "Dynamic Type"]);
    let by_c = s.get(&format!("{BASE}/dynamic-user/?search={prefix}-c&sortBy=user")).await.ok().clone();
    assert_eq!(types(&by_c), ["Manage Locations"]);
    s.finish().await;
}
