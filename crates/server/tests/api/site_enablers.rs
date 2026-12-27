//! The public enablers list: the seeded list against SQL written apart from
//! the route's, then throwaway accounts for who is listed and who is not,
//! search, sort, paging and the picture; the per-client limit.

use axum::body::Body;
use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use crate::common::{
    Fixture, TestApp, adding_accounts, assert_burst, drop_account, every_account, grant, put_picture, request, settled,
    suspended, throwaway,
};

const PATH: &str = "public/enablers/";

/// μIDs of the listed enablers, by name then id, written apart from the route.
async fn expected(pool: &MySqlPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT u.muid FROM `user` u
         WHERE u.suspended_at IS NULL AND u.suspended_by IS NULL
           AND u.id IN (SELECT s.user_id FROM user_settings s WHERE s.is_public = 1)
           AND u.id IN (SELECT rl.user_id FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                        WHERE r.title = 'Enabler' AND rl.verified = 1 AND rl.is_active = 1
                          AND rl.revoked_at IS NULL AND (rl.expires_at IS NULL OR rl.expires_at > UTC_TIMESTAMP()))
         ORDER BY u.full_name, u.id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

fn muids(body: &Value) -> Vec<String> {
    body["response"]["data"].as_array().unwrap().iter().map(|r| r["muid"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn lists_the_seeded_enablers() {
    let _every = every_account().await;
    let Some(t) = TestApp::start().await else { return };
    let (res, shown) = settled(
        || expected(&t.pool),
        || async {
            let res = t.get(&format!("{PATH}?perPage=1000"), None).await;
            let shown = muids(&res.json);
            (res, shown)
        },
    )
    .await;
    let body = res.ok();
    assert!(!shown.is_empty(), "the seed has enablers");
    assert_eq!(body["pagination"]["count"], json!(shown.len()));
    for row in body["data"].as_array().unwrap() {
        let keys: Vec<&str> = row.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["full_name", "muid", "profile_pic"], "three fields only");
        assert_eq!(row["profile_pic"], Value::Null, "no picture files in the test media root");
    }
    let page = t.get(&format!("{PATH}?perPage=7&pageIndex=2"), None).await;
    assert_eq!(muids(&page.json), shown.iter().skip(7).take(7).cloned().collect::<Vec<_>>());
    let default = t.get(PATH, None).await;
    assert_eq!(muids(&default.json), shown.iter().take(10).cloned().collect::<Vec<_>>(), "10 a page by default");
}

/// A throwaway named `{mark} {name}`, with a settings row when `public` is
/// set. Its μID sorts the other way round from its name (`a…` gets
/// `{mark}-z@mulearn`), so a sort by μID differs from one by name.
async fn account(pool: &MySqlPool, mark: &str, name: &str, public: Option<bool>) -> Fixture {
    let mut user = throwaway(pool, "w3en").await;
    user.muid = format!("{mark}-{}@mulearn", char::from(b'z' - (name.as_bytes()[0] - b'a')));
    sqlx::query("UPDATE `user` SET full_name = ?, muid = ? WHERE id = ?")
        .bind(format!("{mark} {name}"))
        .bind(&user.muid)
        .bind(&user.id)
        .execute(pool)
        .await
        .unwrap();
    if let Some(public) = public {
        sqlx::query(
            "INSERT INTO user_settings (id, user_id, is_public, updated_by, updated_at, created_by, created_at)
             VALUES (UUID(), ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&user.id)
        .bind(public)
        .bind(&user.id)
        .bind(&user.id)
        .execute(pool)
        .await
        .unwrap();
    }
    user
}

/// The μIDs of the two users, by id.
async fn by_id(pool: &MySqlPool, ids: [&str; 2]) -> Vec<String> {
    let sql = "SELECT muid FROM `user` WHERE id IN (?, ?) ORDER BY id";
    sqlx::query_scalar(sql).bind(ids[0]).bind(ids[1]).fetch_all(pool).await.unwrap()
}

#[tokio::test]
async fn who_is_listed_search_sort_and_paging() {
    let _adding = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let pool = &t.pool;
    let mark = format!("w3en{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let good = account(pool, &mark, "a good", Some(true)).await;
    grant(pool, &good, "Enabler", true, true).await;
    let twice = account(pool, &mark, "b twice", Some(true)).await;
    grant(pool, &twice, "Enabler", true, true).await;
    grant(pool, &twice, "Enabler", true, true).await;
    let mut hidden = Vec::new();
    for (name, public, title, verified, active) in [
        ("c unverified", Some(true), "Enabler", false, true),
        ("d revoked", Some(true), "Enabler", true, false),
        ("e private", Some(false), "Enabler", true, true),
        ("f no settings", None, "Enabler", true, true),
        ("g suspended", Some(true), "Enabler", true, true),
        ("h lead", Some(true), "Lead Enabler", true, true),
        ("i mentor", Some(true), "Mentor", true, true),
        ("j taken back", Some(true), "Enabler", true, true),
        ("k expired", Some(true), "Enabler", true, true),
    ] {
        let user = account(pool, &mark, name, public).await;
        grant(pool, &user, title, verified, active).await;
        hidden.push(user);
    }
    suspended(pool, &hidden[4].id, true).await;
    for (user, change) in
        [(&hidden[7], "revoked_at = UTC_TIMESTAMP()"), (&hidden[8], "expires_at = UTC_TIMESTAMP() - INTERVAL 1 MINUTE")]
    {
        let sql = format!("UPDATE user_role_link SET {change} WHERE user_id = ?");
        sqlx::query(sqlx::AssertSqlSafe(sql)).bind(&user.id).execute(pool).await.unwrap();
    }
    put_picture(&t.media, "profile", &good.id);

    let get = |query: String| {
        let t = &t;
        async move { t.get(&format!("{PATH}?{query}"), None).await }
    };
    let listed = get(format!("search={mark}&perPage=100")).await;
    let by_name_desc = get(format!("search={mark}&sortBy=-full_name")).await;
    let by_muid = get(format!("search={mark}&sortBy=muid")).await;
    let unknown_sort = get(format!("search={mark}&sortBy=email")).await;
    let second_page = get(format!("search={mark}&perPage=1&pageIndex=2")).await;
    let private_by_muid = get(format!("search={}", hidden[2].muid)).await;
    let good_by_muid = get(format!("search={}", good.muid)).await;
    sqlx::query("UPDATE `user` SET full_name = ? WHERE id IN (?, ?)")
        .bind(format!("{mark} same"))
        .bind(&good.id)
        .bind(&twice.id)
        .execute(pool)
        .await
        .unwrap();
    let same_names = get(format!("search={mark}")).await;
    let same_names_sorted = get(format!("search={mark}&sortBy=-full_name")).await;
    sqlx::query("UPDATE user_settings SET is_public = 0 WHERE user_id = ?").bind(&good.id).execute(pool).await.unwrap();
    let gone_private = get(format!("search={mark}")).await;
    let by_id_sql = by_id(pool, [&good.id, &twice.id]).await;
    for user in hidden.iter().chain([&good, &twice]) {
        drop_account(pool, user).await;
    }

    let pic = format!("http://media.test/muback-media/user/profile/{}.png", good.id);
    assert_eq!(
        listed.json,
        json!({
            "hasError": false, "statusCode": 200, "message": {"general": []},
            "response": {
                "data": [
                    {"full_name": format!("{mark} a good"), "muid": good.muid, "profile_pic": pic},
                    {"full_name": format!("{mark} b twice"), "muid": twice.muid, "profile_pic": null},
                ],
                "pagination": {"count": 2, "totalPages": 1, "isNext": false, "isPrev": false, "nextPage": null},
            },
        }),
        "verified, active Enabler links in force of public, active accounts only, each listed once (E-Q7)"
    );
    assert_eq!(muids(&by_name_desc.json), [twice.muid.as_str(), good.muid.as_str()]);
    assert_eq!(muids(&by_muid.json), [twice.muid.as_str(), good.muid.as_str()]);
    assert_eq!(muids(&unknown_sort.json), [good.muid.as_str(), twice.muid.as_str()], "unknown keys keep the default");
    assert_eq!(muids(&second_page.json), [twice.muid.as_str()]);
    assert_eq!(
        second_page.json["response"]["pagination"],
        json!({"count": 2, "totalPages": 2, "isNext": false, "isPrev": true, "nextPage": null})
    );
    assert_eq!(muids(&private_by_muid.json), Vec::<String>::new(), "search does not reveal a private profile");
    assert_eq!(muids(&good_by_muid.json), [good.muid.as_str()]);
    assert_eq!(muids(&same_names.json), by_id_sql, "equal names: by id");
    assert_eq!(muids(&same_names_sorted.json), by_id_sql, "a requested sort still breaks ties by id, ascending");
    assert_eq!(muids(&gone_private.json), [twice.muid.as_str()], "going private leaves the list at once");
}

#[tokio::test]
async fn sixty_a_minute_per_client() {
    let Some(t) = TestApp::start().await else { return };
    let from = |ip: &str| {
        request("GET", &format!("{PATH}?search=w3-nobody-at-all"), None)
            .header("x-forwarded-for", ip)
            .body(Body::empty())
            .unwrap()
    };
    let rate = platform::throttle::Rate::per_minute(60);
    let start = std::time::Instant::now();
    let mut served = 0;
    let res = loop {
        let res = t.call(from("198.51.100.7")).await;
        if res.status != StatusCode::OK {
            break res;
        }
        served += 1;
        assert!(served <= rate.limit * 2, "never throttled after {served}");
    };
    assert_eq!(res.status, StatusCode::TOO_MANY_REQUESTS);
    assert_burst(rate, served, start.elapsed());
    assert!(res.general().unwrap().starts_with("Request was throttled. Expected available in "), "{}", res.json);
    assert!(res.headers.contains_key("retry-after"));
    assert_eq!(t.call(from("198.51.100.8")).await.status, StatusCode::OK);
}
