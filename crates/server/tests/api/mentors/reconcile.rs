//! The IG grant reconcile of one application (`mentors::igs::set_grants`,
//! Django `reconcile_mentor_ig_grants`): rows read by application and
//! changed by key, old grants reactivated before new ones are made.

use super::{Team, application, grants, ig};
use crate::common::{TestApp, adding_accounts};

type Grant = (String, Option<String>, bool);

/// Reconciles `app` to `wanted` as `me`; its grants, sorted.
async fn set(pool: &sqlx::MySqlPool, app: &str, me: &str, wanted: &[&String]) -> Vec<Grant> {
    let wanted: Vec<String> = wanted.iter().map(|g| (*g).clone()).collect();
    let mut conn = pool.acquire().await.unwrap();
    mentors::igs::set_grants(&mut conn, app, &wanted, me).await.unwrap();
    let mut got = grants(pool, app).await;
    got.sort();
    got
}

#[tokio::test]
async fn grants_follow_the_wanted_groups() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let team = Team::new(&t.pool, "rec", 1).await;
    let ((a, _), (b, _), (c, _)) = (ig(&t.pool, 0).await, ig(&t.pool, 1).await, ig(&t.pool, 2).await);
    let app = application(&t.pool, team.user(0), team.user(0), "IG_MENTOR", "APPROVED", None, &[&a]).await;
    let me = team.id(0);
    let row = |g: &String, on: bool| ("IG_MENTOR".to_owned(), Some(g.to_lowercase()), on);
    let sorted = |mut v: Vec<Grant>| {
        v.sort();
        v
    };
    assert_eq!(set(&t.pool, &app, me, &[&a, &b]).await, sorted(vec![row(&a, true), row(&b, true)]));
    assert_eq!(set(&t.pool, &app, me, &[&b]).await, sorted(vec![row(&a, false), row(&b, true)]), "a goes off");
    let revoked_by: Option<String> = sqlx::query_scalar(
        "SELECT revoked_by FROM mentor_scope_grant WHERE application_id = ? AND scope_id = ? AND is_active = 0",
    )
    .bind(&app)
    .bind(&a)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(revoked_by.as_deref(), Some(team.id(0)));
    // `a` comes back on its old row; `c` is new; `b` goes off.
    let got = set(&t.pool, &app, me, &[&a, &c]).await;
    assert_eq!(got, sorted(vec![row(&a, true), row(&b, false), row(&c, true)]), "one row per group");
    let cleared: Option<String> = sqlx::query_scalar(
        "SELECT revoked_by FROM mentor_scope_grant WHERE application_id = ? AND scope_id = ? AND is_active = 1",
    )
    .bind(&app)
    .bind(&a)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(cleared, None, "a reactivated grant forgets its revoke");
    assert_eq!(
        set(&t.pool, &app, me, &[]).await,
        sorted(vec![row(&a, false), row(&b, false), row(&c, false)]),
        "none wanted"
    );
    team.drop(&t.pool).await;
}
