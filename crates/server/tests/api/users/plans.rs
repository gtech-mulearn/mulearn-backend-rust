//! Query plans of the admin lists: the verification queues read the pending
//! links first, and each count reads only what its filter needs yet counts
//! what the rows show. The tests hold the users lock: a link another test
//! adds between the two counts would make them differ.

use platform::paged::List;
use platform::sql::Where;
use sqlx::{MySqlPool, Row};

use super::lock;
use crate::common::TestApp;

/// The tables of `sql`'s plan, in the order MySQL reads them.
async fn plan(pool: &MySqlPool, sql: &str, w: &Where) -> Vec<String> {
    let sql = format!("EXPLAIN {sql}");
    let rows = platform::bind_args!(sqlx::query(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
        .fetch_all(pool)
        .await
        .unwrap();
    rows.iter().map(|r| r.try_get::<Option<String>, _>("table").unwrap().unwrap_or_default()).collect()
}

/// The count's plan and the page's plan of `list` under `w`.
async fn plans(pool: &MySqlPool, list: &List<'_>, w: &Where) -> [Vec<String>; 2] {
    let filter = w.sql();
    let count = format!("SELECT COUNT(*) {} WHERE {filter}", list.count_from);
    let page = format!("{} WHERE {filter} ORDER BY {} LIMIT 20", list.select, list.default_order);
    [plan(pool, &count, w).await, plan(pool, &page, w).await]
}

/// `list`'s count under `w`, and the number of rows its select returns.
async fn counts(pool: &MySqlPool, list: &List<'_>, w: &Where) -> (i64, i64) {
    let filter = w.sql();
    let mut out = [0_i64; 2];
    let sqls = [
        format!("SELECT COUNT(*) {} WHERE {filter}", list.count_from),
        format!("SELECT COUNT(*) FROM ({} WHERE {filter}) x", list.select),
    ];
    for (n, sql) in out.iter_mut().zip(sqls) {
        *n = platform::bind_args!(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), w.args().iter().cloned())
            .fetch_one(pool)
            .await
            .unwrap();
    }
    (out[0], out[1])
}

#[tokio::test]
async fn the_org_queue_reads_pending_links_before_their_users() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    for (search, read) in [(None, &["l", "u"][..]), (Some("a"), &["l", "o", "u"][..])] {
        let w = users::org_verify::filter(&users::org_verify::Scope::All, search);
        let count_from = users::org_verify::count_from(search.is_some());
        let list = List { count_from, ..users::org_verify::PENDING };
        let [mut count, page] = plans(&t.pool, &list, &w).await;
        for tables in [&count, &page] {
            assert_eq!(tables.first().map(String::as_str), Some("l"), "{tables:?}");
        }
        count.sort();
        assert_eq!(count, read, "the count reads the organisation only for a search");
        let (count, rows) = counts(&t.pool, &list, &w).await;
        assert!(rows > 0, "the seed holds pending organisation links");
        assert_eq!(count, rows, "{search:?}");
    }
}

#[tokio::test]
async fn the_role_queue_reads_pending_links_before_their_users() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let queue = users::verification::QUEUE;
    let w = users::verification::filter(None, true);
    for tables in plans(&t.pool, &queue, &w).await {
        assert_eq!(tables.first().map(String::as_str), Some("l"), "{tables:?}");
    }
    let mut count = plans(&t.pool, &queue, &w).await[0].clone();
    count.sort();
    assert_eq!(count, ["l", "r", "u"], "the count leaves out the place");
    let (count, rows) = counts(&t.pool, &queue, &w).await;
    assert!(rows > 0, "the seed holds pending role links");
    assert_eq!(count, rows);
}

#[tokio::test]
async fn the_admin_user_count_reads_the_wallet_and_level_only_when_filtered_by_them() {
    let Some(t) = TestApp::start().await else { return };
    let _lock = lock().await;
    let level: String = sqlx::query_scalar(
        "SELECT lv.name FROM level lv JOIN user_lvl_link ul ON ul.level_id = lv.id ORDER BY lv.id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let by_level = format!("level={level}");
    let cases = [
        (None, &["u"][..]),
        (Some("minKarma=1"), &["u", "w"][..]),
        (Some(by_level.as_str()), &["u", "ul", "lv"][..]),
        (Some("search=an"), &["u", "ul", "lv"][..]),
        (Some("minKarma=1&search=an"), &["u", "w", "ul", "lv"][..]),
    ];
    for (raw, tables) in cases {
        let filter = users::admin::filter(raw).unwrap();
        let list = List { count_from: filter.count_from, ..users::admin::USERS };
        let mut read = plans(&t.pool, &list, &filter.w).await[0].clone();
        read.sort();
        let mut want = tables.to_vec();
        want.sort_unstable();
        assert_eq!(read, want, "{raw:?}");
        let (count, rows) = counts(&t.pool, &list, &filter.w).await;
        assert!(rows > 0);
        assert_eq!(count, rows, "{raw:?}");
    }
}

#[tokio::test]
async fn the_active_user_count_scans_rather_than_probing_the_suspension_index() {
    let Some(t) = TestApp::start().await else { return };
    let sql = format!("EXPLAIN SELECT COUNT(*) FROM `user` u WHERE {}", platform::db::ACTIVE);
    let row = sqlx::query(sqlx::AssertSqlSafe(sql)).fetch_one(&t.pool).await.unwrap();
    let key: Option<String> = row.try_get("key").unwrap();
    assert_eq!(key, None, "an index on a column that is almost always NULL looks up every active row");
}
