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
    let w = users::org_verify::filter(&users::org_verify::Scope::All, None);
    for tables in plans(&t.pool, &users::org_verify::PENDING, &w).await {
        assert_eq!(tables.first().map(String::as_str), Some("l"), "{tables:?}");
    }
    let (count, rows) = counts(&t.pool, &users::org_verify::PENDING, &w).await;
    assert!(rows > 0, "the seed holds pending organisation links");
    assert_eq!(count, rows);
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
    for (raw, tables) in [(None, &["u"][..]), (Some("minKarma=1"), &["u", "w", "ul", "lv"][..])] {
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
