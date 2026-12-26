//! Signed tokens, users picked from the seed, and small fixtures.

use std::path::Path;
use std::sync::LazyLock;

use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use sqlx::MySqlPool;
use tokio::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};

/// HS256 key the test server trusts (never the real `SECRET_KEY`).
pub const SECRET: &str = "mulearn-rs-integration-test-key";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Signs any payload with [`SECRET`] (HS256).
pub fn sign(payload: &Value) -> String {
    let input = format!("{}.{}", b64(br#"{"alg":"HS256","typ":"JWT"}"#), b64(payload.to_string().as_bytes()));
    let mut mac = Hmac::<Sha256>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(input.as_bytes());
    format!("{input}.{}", b64(&mac.finalize().into_bytes()))
}

/// A valid main access token for one user (one hour).
pub fn token(user: &Fixture) -> String {
    let now = chrono::Utc::now();
    sign(&json!({
        "id": user.id,
        "muid": user.muid,
        "roles": [],
        "expiry": (now + chrono::Duration::hours(1)).format("%Y-%m-%d %H:%M:%S+00:00").to_string(),
        "tokenType": "access",
        "iat": now.timestamp(),
    }))
}

/// A user picked from the seeded data.
#[derive(Debug, Clone)]
pub struct Fixture {
    pub id: String,
    pub muid: String,
}

/// Students that appear on the boards: active, in the guild, Student role, a college.
pub const ON_BOARD: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL AND u.exist_in_guild = 1
    AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id AND r.title = 'Student')
    AND EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                WHERE l.user_id = u.id AND o.org_type = 'College')";

/// Active users with a public profile.
pub const PUBLIC: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.is_public = 1)";

/// When this test process started, to the second below. An account
/// created since is a test's own (signup tests make them, with random ids
/// that sort anywhere), never a fixture: `user.created_at` has whole
/// seconds, and MySQL rounds, so an account made after the start never
/// reads as older than this.
pub fn run_start() -> chrono::NaiveDateTime {
    static START: LazyLock<chrono::NaiveDateTime> = LazyLock::new(|| {
        let now = chrono::Utc::now().naive_utc();
        now - chrono::Duration::nanoseconds(i64::from(chrono::Timelike::nanosecond(&now)))
    });
    *START
}

/// The accounts a fixture may be: those older than [`run_start`], but no
/// [`throwaway`] a killed run left behind (it may still hold that run's roles).
pub const SEEDED: &str = "u.created_at < ? AND u.muid NOT LIKE 'rs-tmp-%'";

static ACCOUNTS: RwLock<()> = RwLock::const_new(());

/// Held by a test that adds accounts, for the rest of the test: a test
/// that counts every account waits until it is done.
pub async fn adding_accounts() -> RwLockReadGuard<'static, ()> {
    ACCOUNTS.read().await
}

/// A fresh active account, made after [`run_start`] so no [`pick`] meets
/// it: for a test that suspends or erases an account, which would shift
/// another test's pick. Hold [`adding_accounts`] while it exists, and take
/// it away with [`drop_account`].
pub async fn throwaway(pool: &MySqlPool, tag: &str) -> Fixture {
    run_start();
    let id = uuid::Uuid::new_v4().to_string();
    let muid = format!("rs-tmp-{tag}-{}@mulearn", &id[..8]);
    sqlx::query(
        "INSERT INTO `user` (id, full_name, muid, email, admin, exist_in_guild, created_at, interested_in_work,
                             interested_in_gig_work)
         VALUES (?, 'Throwaway', ?, ?, 0, 0, UTC_TIMESTAMP(), 0, 0)",
    )
    .bind(&id)
    .bind(&muid)
    .bind(format!("rs-tmp-{tag}-{}@example.com", &id[..8]))
    .execute(pool)
    .await
    .unwrap();
    Fixture { id, muid }
}

/// Removes a [`throwaway`] account, its audit rows first.
/// Deletes the broadcasts `filter` selects (alias `b`, its `?` bound to
/// `args` in order) and their receipts. The ids are read first without
/// locks and deleted by id: a filtered delete locks every row it scans, and
/// two tests cleaning at once deadlocked on that.
pub async fn drop_broadcasts(pool: &MySqlPool, filter: &str, args: &[&str]) {
    let sql = format!("SELECT b.id FROM broadcast_notification b WHERE {filter}");
    let q = args.iter().fold(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), |q, a| q.bind(a.to_string()));
    let ids: Vec<String> = q.fetch_all(pool).await.unwrap();
    if ids.is_empty() {
        return;
    }
    for sql in [
        "DELETE FROM broadcast_notification_read WHERE broadcast_id IN ({ids})",
        "DELETE FROM broadcast_notification WHERE id IN ({ids})",
    ] {
        platform::sql::query_in(sql, &[], &ids).execute(pool).await.unwrap();
    }
}

pub async fn drop_account(pool: &MySqlPool, user: &Fixture) {
    let sql = "DELETE FROM system_action_log WHERE actor_user_id = ? OR subject_user_id = ?";
    sqlx::query(sql).bind(&user.id).bind(&user.id).execute(pool).await.unwrap();
    sqlx::query("DELETE FROM `user` WHERE id = ?").bind(&user.id).execute(pool).await.unwrap();
}

/// Held by a test that counts every account (a list of all users, a
/// broadcast to everyone): no test adds one meanwhile.
pub async fn every_account() -> RwLockWriteGuard<'static, ()> {
    ACCOUNTS.write().await
}

/// The `offset`-th user (by id) matching `filter`, among the accounts that
/// existed before the run ([`SEEDED`]). Each test uses its own offset so
/// parallel tests never write to the same user.
pub async fn pick(pool: &MySqlPool, filter: &str, offset: u32) -> Fixture {
    let sql = format!(
        "SELECT u.id, u.muid FROM `user` u WHERE ({filter}) AND {SEEDED} ORDER BY u.id LIMIT 1 OFFSET {offset}"
    );
    let (id, muid): (String, String) = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(run_start())
        .fetch_one(pool)
        .await
        .unwrap_or_else(|e| panic!("no fixture for {filter} at {offset}: {e}"));
    Fixture { id, muid }
}

/// The `offset`-th active interest group by id among those that existed
/// before the run (`created_at` older than [`run_start`]): `(id, code)`.
/// Other tests add and remove active groups while this one runs.
pub async fn seeded_ig(pool: &MySqlPool, offset: u32) -> (String, String) {
    let sql = format!(
        "SELECT id, code FROM interest_group WHERE status = 'active' AND created_at < ? ORDER BY id LIMIT 1 OFFSET {offset}"
    );
    sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(run_start())
        .fetch_one(pool)
        .await
        .unwrap_or_else(|e| panic!("no seeded interest group at {offset}: {e}"))
}

/// A one-pixel PNG.
pub const PNG: &[u8] = &[
    0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8,
    6, 0, 0, 0, 0x1f, 0x15, 0xc4, 0x89, 0, 0, 0, 13, b'I', b'D', b'A', b'T', 0x78, 0x9c, 0x63, 0, 1, 0, 0, 5, 0, 1,
    0x0d, 0x0a, 0x2d, 0xb4, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, b'B', 0x60, 0x82,
];

/// Writes `user/<kind>/<id>.png` under the media root.
pub fn put_picture(media: &Path, kind: &str, id: &str) {
    let dir = media.join("user").join(kind);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{id}.png")), PNG).unwrap();
}

/// Percent-encodes every byte but ASCII letters and digits.
pub fn form_encode(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// The events `user` may see (ADR 0030) as SQL on events `e`, written
/// independently of `events::visibility` (`None`: anonymous).
pub fn visible_events(user: Option<&str>) -> String {
    let Some(id) = user else { return "e.scope = 'global'".to_owned() };
    let orgs = format!("SELECT org_id FROM user_organization_link WHERE user_id = '{id}' AND verified = 1");
    let igs = format!("SELECT ig_id FROM user_ig_link WHERE user_id = '{id}' AND is_active = 1");
    format!(
        "(e.scope = 'global' OR (e.scope IN ('campus', 'company') AND e.scope_org_id IN ({orgs}))
          OR (e.scope = 'ig' AND e.scope_ig_id IN ({igs}))
          OR (e.scope = 'campus_ig' AND e.scope_org_id IN ({orgs}) AND e.scope_ig_id IN ({igs})))"
    )
}

/// Users who are not suspended (on `user u`).
pub const ACTIVE: &str = "u.suspended_at IS NULL AND u.suspended_by IS NULL";
/// The seed's Admins link: verified, active and not given to oneself.
pub const SEED_ADMIN: &str = "EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
    WHERE rl.user_id = u.id AND r.title = 'Admins' AND rl.verified = 1 AND rl.is_active = 1
      AND rl.created_by <> rl.user_id)";

/// The seed's Admin.
pub async fn admin(pool: &MySqlPool) -> Fixture {
    pick(pool, &format!("{ACTIVE} AND {SEED_ADMIN}"), 0).await
}

/// An active user who is no Admin.
pub async fn someone(pool: &MySqlPool) -> Fixture {
    pick(pool, &format!("{ACTIVE} AND NOT {SEED_ADMIN}"), 0).await
}

/// `[{id, <key>: value}]` from the `(id, value)` rows of `sql`, in order.
pub async fn pairs(pool: &MySqlPool, sql: &str, key: &str) -> Value {
    let rows: Vec<(String, String)> =
        sqlx::query_as(sqlx::AssertSqlSafe(sql.to_owned())).fetch_all(pool).await.unwrap();
    Value::Array(rows.into_iter().map(|(id, v)| json!({"id": id, key: v})).collect())
}

/// The microseconds stored in `table.column` of row `id` (`None` when the
/// value is null): 0 for Django's whole-second `get_current_utc_time()`.
pub async fn fraction(pool: &MySqlPool, table: &str, column: &str, id: &str) -> Option<u32> {
    let sql = format!("SELECT MICROSECOND(`{column}`) FROM `{table}` WHERE id = ?");
    let got: Option<i64> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(pool).await.unwrap_or_else(|e| panic!("{e}"));
    got.map(|n| u32::try_from(n).unwrap())
}

/// Asserts that the typed notices whose key names `token` exist and carry a
/// whole-second occurrence (Django's `get_current_utc_time().isoformat()`).
pub async fn assert_whole_keys(pool: &MySqlPool, token: &str) {
    let sql = "SELECT dedupe_key FROM notification WHERE dedupe_key LIKE ?
               UNION ALL SELECT dedupe_key FROM broadcast_notification WHERE dedupe_key LIKE ?";
    let like = format!("%{token}%");
    let keys: Vec<String> = sqlx::query_scalar(sql).bind(&like).bind(&like).fetch_all(pool).await.unwrap();
    assert!(!keys.is_empty(), "no notice key names {token}");
    assert!(keys.iter().all(|k| !k.contains('.')), "{keys:?}");
}

/// Deletes the notifications `filter` selects (its `?` bound to `args` in
/// order): the ids are read without locks and deleted by key, so two tests
/// cleaning at once never deadlock on a scan.
pub async fn drop_notifications(pool: &MySqlPool, filter: &str, args: &[&str]) {
    let sql = format!("SELECT id FROM notification WHERE {filter}");
    let q = args.iter().fold(sqlx::query_scalar(sqlx::AssertSqlSafe(sql)), |q, a| q.bind(a.to_string()));
    let ids: Vec<String> = q.fetch_all(pool).await.unwrap();
    for chunk in ids.chunks(500) {
        platform::sql::query_in("DELETE FROM notification WHERE id IN ({ids})", &[], chunk)
            .execute(pool)
            .await
            .unwrap();
    }
}
