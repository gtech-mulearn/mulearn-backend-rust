//! The role list, its CSV, a role's holders, and the paths Rust leaves alone.

use std::io::Read;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{R, drop_marked, link, mark, name, role};
use crate::common::{
    TestApp, adding_accounts, admin, drop_account, form_encode, put_picture, someone, suspended, throwaway, token,
};

const NO_ROLE: &str = "You do not have the required role to access this page.";

fn titles(page: &Value) -> Vec<String> {
    page["data"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn the_list_searches_sorts_and_counts_verified_members() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let ra = role(&t.pool, &format!("{m} ra"), &admin).await;
    let rb = role(&t.pool, &format!("{m} rb"), &admin).await;
    let rc = role(&t.pool, &format!("{m} rc"), &admin).await;
    let users = [throwaway(&t.pool, "rl1").await, throwaway(&t.pool, "rl2").await, throwaway(&t.pool, "rl3").await];
    link(&t.pool, &users[0], &ra, true).await;
    link(&t.pool, &users[1], &ra, true).await;
    link(&t.pool, &users[2], &ra, false).await;
    link(&t.pool, &users[0], &rb, true).await;
    // Pending links do not count: rc has more links than rb, and no member.
    link(&t.pool, &users[1], &rc, false).await;
    link(&t.pool, &users[2], &rc, false).await;
    let (ma, mb, mc) = (format!("{m} ra"), format!("{m} rb"), format!("{m} rc"));

    let res = t.get(&format!("{R}/?search={m}&sortBy=-members"), Some(&tok)).await;
    let page = res.ok();
    assert_eq!(titles(page), [ma.as_str(), mb.as_str(), mc.as_str()]);
    let row = &page["data"][0];
    let at: chrono::NaiveDateTime =
        sqlx::query_scalar("SELECT updated_at FROM role WHERE id = ?").bind(&ra).fetch_one(&t.pool).await.unwrap();
    let at = at.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let who = name(&t.pool, &admin).await;
    assert_eq!(
        *row,
        json!({"id": ra, "updated_by": who, "created_by": who, "members": 2, "title": ma, "description": "test role",
               "updated_at": at, "created_at": at, "is_execom_role": false})
    );
    assert_eq!(page["data"][1]["members"], 1);
    assert_eq!(page["data"][2]["members"], 0);
    assert_eq!(page["pagination"]["count"], 3);

    let page = t.get(&format!("{R}/?search={m}&sortBy=members&perPage=2"), Some(&tok)).await;
    let page = page.ok();
    assert_eq!(titles(page), [mc.as_str(), mb.as_str()]);
    assert_eq!(
        page["pagination"],
        json!({"count": 3, "totalPages": 2, "isNext": true, "isPrev": false, "nextPage": 2})
    );
    // Default order is the primary key; searches fold case.
    let page = t.get(&format!("{R}/?search={}", m.to_uppercase()), Some(&tok)).await;
    let mut ids = vec![ra.clone(), rb.clone(), rc.clone()];
    ids.sort();
    let got: Vec<&str> = page.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(got, ids);
    let page = t.get(&format!("{R}/?search={m}&sortBy=-title&perPage=1&pageIndex=2"), Some(&tok)).await;
    assert_eq!(titles(page.ok()), [mb.as_str()]);
    let page = t.get(&format!("{R}/?search={}&sortBy=title&perPage=1000", form_encode(&who)), Some(&tok)).await;
    assert!(titles(page.ok()).contains(&ma), "editors' names are searched");

    let learner = token(&someone(&t.pool).await);
    let res = t.get(&format!("{R}/"), Some(&learner)).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(NO_ROLE)));

    drop_marked(&t.pool, &m).await;
    for u in &users {
        drop_account(&t.pool, u).await;
    }
}

#[tokio::test]
async fn the_csv_lists_every_role_with_its_members() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let m = mark();
    let a = role(&t.pool, &format!("{m}, quoted"), &admin).await;
    let holder = throwaway(&t.pool, "rcsv").await;
    link(&t.pool, &holder, &a, true).await;

    let res = t.get(&format!("{R}/csv/"), Some(&token(&admin))).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers["content-disposition"], "attachment; filename=\"Roles.csv\"");
    assert_eq!(res.headers["content-encoding"], "gzip");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert_eq!(lines[0], "id,updated_by,created_by,members,title,description,updated_at,created_at,is_execom_role");
    let at: chrono::NaiveDateTime =
        sqlx::query_scalar("SELECT updated_at FROM role WHERE id = ?").bind(&a).fetch_one(&t.pool).await.unwrap();
    let at = at.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let who = name(&t.pool, &admin).await;
    let title = format!("{m}, quoted");
    let cells: Vec<String> =
        [a.as_str(), &who, &who, "1", &title, "test role", &at, &at, "False"].iter().map(|c| (*c).to_owned()).collect();
    let mine = platform::csv_export::line(&cells);
    assert!(lines.contains(&mine.trim_end()), "{text}");
    let ids: Vec<&str> = lines[1..].iter().filter(|l| !l.is_empty()).map(|l| l.split(',').next().unwrap()).collect();
    let distinct: std::collections::BTreeSet<&str> = ids.iter().copied().collect();
    assert_eq!(ids.len(), distinct.len(), "no role twice");
    assert!(ids.len() > 24, "every role, not one page");

    let res = t.get(&format!("{R}/csv/"), Some(&token(&someone(&t.pool).await))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    drop_marked(&t.pool, &m).await;
    drop_account(&t.pool, &holder).await;
}

#[tokio::test]
async fn holders_are_the_active_linked_users_with_their_verified_flag() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let m = mark();
    let r = role(&t.pool, &format!("{m} held"), &admin).await;
    let mut users = [throwaway(&t.pool, "rh1").await, throwaway(&t.pool, "rh2").await];
    link(&t.pool, &users[0], &r, true).await;
    link(&t.pool, &users[0], &r, false).await;
    link(&t.pool, &users[1], &r, false).await;
    let gone = throwaway(&t.pool, "rh3").await;
    link(&t.pool, &gone, &r, true).await;
    suspended(&t.pool, &gone.id, true).await;
    let lone = throwaway(&t.pool, "rh4").await;
    put_picture(&t.media, "profile", &users[0].id);
    users.sort_by(|x, y| x.id.cmp(&y.id));
    let verified = |id: &str| id != users.iter().find(|u| u.muid.contains("-rh2-")).unwrap().id;

    let res = t.get(&format!("{R}/user-role/{r}/"), Some(&tok)).await;
    let expected: Vec<Value> = users
        .iter()
        .map(|u| json!({"id": u.id, "full_name": "Throwaway", "muid": u.muid, "verified": verified(&u.id)}))
        .collect();
    assert_eq!(res.ok()["data"], json!(expected));
    assert_eq!(res.ok()["pagination"]["count"], 2);
    let res = t.get(&format!("{R}/bulk-assign/{r}/"), Some(&tok)).await;
    let expected: Vec<Value> = users
        .iter()
        .map(|u| {
            let pic = u.muid.contains("-rh1-").then(|| format!("http://media.test/muback-media/user/profile/{}.png", u.id));
            json!({"id": u.id, "muid": u.muid, "full_name": "Throwaway", "profile_pic": pic, "verified": verified(&u.id)})
        })
        .collect();
    assert_eq!(res.ok()["data"], json!(expected));

    let mut by_muid: Vec<&str> = users.iter().map(|u| u.muid.as_str()).collect();
    by_muid.sort_unstable_by(|x, y| y.cmp(x));
    for path in ["user-role", "bulk-assign"] {
        let res = t.get(&format!("{R}/{path}/{r}/?sortBy=-muid"), Some(&tok)).await;
        let got: Vec<&str> = res.ok()["data"].as_array().unwrap().iter().map(|u| u["muid"].as_str().unwrap()).collect();
        assert_eq!(got, by_muid, "{path}");
        let res = t.get(&format!("{R}/{path}/{r}/?search={}", users[1].muid), Some(&tok)).await;
        assert_eq!(res.ok()["data"].as_array().unwrap().len(), 1, "{path}");
        assert_eq!(res.ok()["data"][0]["id"], json!(users[1].id));
        let res = t.get(&format!("{R}/{path}/no-such-role/"), Some(&tok)).await;
        assert_eq!(res.ok()["data"], json!([]));
        let res = t.get(&format!("{R}/{path}/{r}/"), Some(&token(&lone))).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }

    drop_marked(&t.pool, &m).await;
    for u in users.iter().chain([&gone, &lone]) {
        drop_account(&t.pool, u).await;
    }
}

#[tokio::test]
async fn pairs_django_could_not_serve_answer_405_and_the_granting_routes_are_served() {
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    let some = format!("{R}/some-id/");
    let bulk_all = format!("{R}/bulk-assign/");
    let bulk_one = format!("{R}/bulk-assign/some-id/");
    let holders = format!("{R}/user-role/some-id/");
    let grants = format!("{R}/user-role/");
    let root = format!("{R}/");
    let excel = format!("{R}/bulk-assign-excel/");
    let template = format!("{R}/base-template/");
    for (method, path) in [
        ("PATCH", &root),
        ("DELETE", &root),
        ("GET", &some),
        ("POST", &some),
        ("PUT", &some),
        ("GET", &bulk_all),
        ("POST", &bulk_all),
        ("PUT", &bulk_all),
        ("PATCH", &bulk_all),
        ("DELETE", &bulk_all),
        ("DELETE", &bulk_one),
        ("POST", &holders),
        ("PATCH", &grants),
        ("GET", &excel),
        ("POST", &template),
    ] {
        let res = t.json(method, path, Some(&tok), &json!({})).await;
        assert_eq!(
            (res.status.as_u16(), res.general()),
            (405, Some(format!("Method \"{method}\" not allowed.").as_str())),
            "{method} {path}"
        );
    }
    // The routes that stayed on Django in wave 3 answer here now.
    for (method, path, text) in [
        ("POST", &grants, None),
        ("DELETE", &grants, Some("Role link not found.")),
        ("POST", &bulk_one, Some("Role not found.")),
        ("POST", &excel, Some("File not found.")),
    ] {
        let res = t.json(method, path, Some(&tok), &json!({})).await;
        assert_eq!(res.status, StatusCode::BAD_REQUEST, "{method} {path}: {}", res.json);
        if let Some(text) = text {
            assert_eq!(res.general(), Some(text), "{method} {path}");
        }
    }
    t.json("PUT", &bulk_one, Some(&tok), &json!({})).await.ok();
    let res = t.get(&template, Some(&tok)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json);
}
