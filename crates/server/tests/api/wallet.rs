//! The one wallet writer ([`platform::wallet::add_karma`]) on the database:
//! a signed delta for one or many users, both times stamped, missing
//! wallets created only when asked, and nothing kept when the caller's
//! transaction rolls back. The users are throwaways; their wallets go with
//! them (`wallet.user_id` cascades).

use chrono::NaiveDateTime;
use platform::wallet::{Missing, add_karma};
use sqlx::MySqlPool;

use crate::common::{Pending, adding_accounts, drop_account, throwaway};

const TAG: &str = "w4wal";

/// `(karma, created_by, karma_last_updated_at, updated_at)` of `user`'s wallet.
async fn row(pool: &MySqlPool, user: &str) -> Option<(i64, String, Option<NaiveDateTime>, NaiveDateTime)> {
    sqlx::query_as("SELECT karma, created_by, karma_last_updated_at, updated_at FROM wallet WHERE user_id = ?")
        .bind(user)
        .fetch_optional(pool)
        .await
        .unwrap()
}

/// An old wallet of `user` holding `karma`, both times in 2020.
async fn old_wallet(pool: &MySqlPool, user: &str, karma: i64) {
    sqlx::query(
        "INSERT INTO wallet (id, user_id, karma, coin, karma_last_updated_at, created_by, updated_by, created_at,
                             updated_at)
         VALUES (UUID(), ?, ?, 0, '2020-01-01', ?, ?, '2020-01-01', '2020-01-01')",
    )
    .bind(user)
    .bind(karma)
    .bind(user)
    .bind(user)
    .execute(pool)
    .await
    .unwrap();
}

async fn add(pool: &MySqlPool, users: &[&str], karma: i64, missing: Missing<'_>) {
    let mut tx = pool.begin().await.unwrap();
    add_karma(&mut tx, users, karma, missing).await.unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn a_delta_reaches_every_wallet_named_and_creates_only_when_asked() {
    let _accounts = adding_accounts().await;
    let Some(base) = Pending::new(&[]).await else { return };
    let pool = &base.pool;
    let (a, b, c, by) = (
        throwaway(pool, TAG).await,
        throwaway(pool, TAG).await,
        throwaway(pool, TAG).await,
        throwaway(pool, TAG).await,
    );
    old_wallet(pool, &a.id, 100).await;
    old_wallet(pool, &b.id, 10).await;
    let before = chrono::Utc::now().naive_utc() - chrono::Duration::seconds(5);

    add(pool, &[a.id.as_str(), b.id.as_str(), c.id.as_str()], -4, Missing::Leave).await;
    let (ka, _, last, updated) = row(pool, &a.id).await.unwrap();
    assert_eq!(ka, 96, "a negative delta takes karma off");
    assert!(last.unwrap() > before && updated > before, "both times stamped: {last:?} {updated}");
    assert_eq!(row(pool, &b.id).await.unwrap().0, 6, "every wallet named changes");
    assert_eq!(row(pool, &c.id).await, None, "a missing wallet is left missing");

    add(pool, &[c.id.as_str(), a.id.as_str()], 7, Missing::Create(&by.id)).await;
    let (kc, made_by, last, _) = row(pool, &c.id).await.unwrap();
    assert_eq!((kc, made_by.as_str()), (7, by.id.as_str()), "created empty by the caller's user, then credited");
    assert!(last.is_some());
    assert_eq!(row(pool, &a.id).await.unwrap().0, 103, "an existing wallet keeps its karma and its creator");
    assert_eq!(row(pool, &a.id).await.unwrap().1, a.id);
    assert_eq!(row(pool, &b.id).await.unwrap().0, 6, "a user not named is untouched");

    add(pool, &[] as &[&str], 50, Missing::Create(&by.id)).await;
    assert_eq!(row(pool, &by.id).await, None, "no users, nothing written");
    for u in [a, b, c, by] {
        drop_account(pool, &u).await;
    }
}

#[tokio::test]
async fn the_write_belongs_to_the_callers_transaction() {
    let _accounts = adding_accounts().await;
    let Some(base) = Pending::new(&[]).await else { return };
    let pool = &base.pool;
    let (a, b) = (throwaway(pool, TAG).await, throwaway(pool, TAG).await);
    old_wallet(pool, &a.id, 20).await;

    let mut tx = pool.begin().await.unwrap();
    add_karma(&mut tx, &[a.id.as_str(), b.id.as_str()], 5, Missing::Create(&a.id)).await.unwrap();
    let seen: i64 =
        sqlx::query_scalar("SELECT karma FROM wallet WHERE user_id = ?").bind(&b.id).fetch_one(&mut *tx).await.unwrap();
    assert_eq!(seen, 5, "the caller sees its own write");
    tx.rollback().await.unwrap();
    let (ka, _, last, _) = row(pool, &a.id).await.unwrap();
    assert_eq!((ka, last.map(|t| t.date().to_string())), (20, Some("2020-01-01".to_owned())), "rolled back");
    assert_eq!(row(pool, &b.id).await, None, "the created wallet went with the rollback");
    drop_account(pool, &a).await;
    drop_account(pool, &b).await;
}
