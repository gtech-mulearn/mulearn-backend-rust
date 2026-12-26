//! `Change::commit`: the version bump after a committed write only, and the
//! row locks that queue two writers of the same grant (W5-DYN-5).

use std::time::Duration;

use platform::capability::{Grantee, Outcome, Refusal, kind};
use tokio::task::JoinHandle;

use super::{Audit, Cap};

/// Django's version key, as `Capabilities` names it.
const VERSION: &str = "dynamic_access:version";

impl Cap {
    /// Django's capability version.
    async fn version(&self) -> Option<i64> {
        self.core.django_cache.get_int("test", VERSION).await
    }

    /// Whether the cached grants of `kind` name role `title`.
    async fn cached(&self, kind: &str, title: &str) -> bool {
        self.caps().grants(kind).await.unwrap().roles.contains(title)
    }

    /// A second writer, on its own task: grants `kind` to `target`, or with
    /// `grant_id` re-points that grant to it, then commits.
    fn second(
        &self,
        grantee: Grantee,
        kind: &'static str,
        grant_id: Option<String>,
        target: &str,
    ) -> JoinHandle<Outcome<()>> {
        let (caps, pool, actor, target) =
            (self.caps().clone(), self.pool.clone(), self.actor.id.clone(), target.to_owned());
        tokio::spawn(async move {
            let mut ch = caps.change(pool.begin().await.unwrap(), &actor);
            let out = match grant_id {
                None => ch.grant(grantee, kind, &target).await.unwrap().map(drop),
                Some(id) => ch.repoint(grantee, &id, &target).await.unwrap(),
            };
            ch.commit().await.unwrap();
            out
        })
    }
}

/// Waits a while, then asserts the second writer is still waiting.
async fn still_waiting(second: &JoinHandle<Outcome<()>>) {
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!second.is_finished(), "the second writer must wait for the first one's locks");
}

#[tokio::test]
async fn a_commit_bumps_the_version_once_and_only_after_a_write() {
    let Some(c) = Cap::start().await else { return };
    let (role, title) = c.role("bump", false).await;
    c.core.django_cache.set_int("test", VERSION, 100, 600).await;
    assert!(!c.cached(kind::LC_REPORTS, &title).await);

    let mut ch = c.change().await;
    ch.grant(Grantee::Role, kind::LC_REPORTS, &role).await.unwrap().unwrap();
    assert_eq!(c.version().await, Some(100), "no bump before the commit");
    ch.commit().await.unwrap();
    assert_eq!(c.version().await, Some(101));
    assert!(c.cached(kind::LC_REPORTS, &title).await, "the grant counts at once");

    // Refused writes only: nothing to bump.
    let mut ch = c.change().await;
    let again = ch.grant(Grantee::Role, kind::LC_REPORTS, &role).await.unwrap();
    assert_eq!(again, Err(Refusal::Exists(Grantee::Role)));
    ch.commit().await.unwrap();
    assert_eq!(c.version().await, Some(101));

    // Dropped: rolled back, nothing bumped.
    let mut ch = c.change().await;
    let id = ch.grant(Grantee::Role, kind::CHANNELS, &role).await.unwrap().unwrap();
    drop(ch);
    assert_eq!((c.row(Grantee::Role, &id).await, c.version().await), (None, Some(101)));
    assert_eq!(c.audits("CAPABILITY_GRANT", &id).await, Vec::<Audit>::new());

    let held: (String,) = sqlx::query_as("SELECT id FROM dynamic_role WHERE role = ? AND type = ?")
        .bind(&role)
        .bind(kind::LC_REPORTS)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    let mut ch = c.change().await;
    ch.revoke(Grantee::Role, &held.0).await.unwrap().unwrap();
    ch.commit().await.unwrap();
    assert_eq!(c.version().await, Some(102));
    assert!(!c.cached(kind::LC_REPORTS, &title).await, "the revoke counts at once");
    c.finish().await;
}

#[tokio::test]
async fn two_grants_of_the_same_role_queue_and_the_second_is_refused() {
    let Some(c) = Cap::start().await else { return };
    let (role, _) = c.role("queue", false).await;

    let mut first = c.change().await;
    first.grant(Grantee::Role, kind::HACKATHON, &role).await.unwrap().unwrap();
    let second = c.second(Grantee::Role, kind::HACKATHON, None, &role);
    still_waiting(&second).await;
    first.commit().await.unwrap();

    assert_eq!(second.await.unwrap(), Err(Refusal::Exists(Grantee::Role)));
    assert_eq!(c.count(Grantee::Role, kind::HACKATHON, &role).await, 1);
    c.finish().await;
}

#[tokio::test]
async fn two_grants_to_the_same_user_queue_and_the_second_is_refused() {
    let Some(mut c) = Cap::start().await else { return };
    let user = c.user("cap-queue").await;

    let mut first = c.change().await;
    first.grant(Grantee::User, kind::HACKATHON, &user.id).await.unwrap().unwrap();
    let second = c.second(Grantee::User, kind::HACKATHON, None, &user.id);
    still_waiting(&second).await;
    first.commit().await.unwrap();

    assert_eq!(second.await.unwrap(), Err(Refusal::Exists(Grantee::User)));
    assert_eq!(c.count(Grantee::User, kind::HACKATHON, &user.id).await, 1);
    c.finish().await;
}

#[tokio::test]
async fn two_repoints_to_the_same_role_queue_and_the_second_is_refused() {
    let Some(c) = Cap::start().await else { return };
    let ((one, _), (two, _), (to, _)) =
        (c.role("q1", false).await, c.role("q2", false).await, c.role("qto", false).await);
    let mut ch = c.change().await;
    let first_id = ch.grant(Grantee::Role, kind::CHANNELS, &one).await.unwrap().unwrap();
    let second_id = ch.grant(Grantee::Role, kind::CHANNELS, &two).await.unwrap().unwrap();
    ch.commit().await.unwrap();

    let mut first = c.change().await;
    assert_eq!(first.repoint(Grantee::Role, &first_id, &to).await.unwrap(), Ok(()));
    let second = c.second(Grantee::Role, kind::CHANNELS, Some(second_id.clone()), &to);
    still_waiting(&second).await;
    first.commit().await.unwrap();

    assert_eq!(second.await.unwrap(), Err(Refusal::Exists(Grantee::Role)));
    assert_eq!(c.count(Grantee::Role, kind::CHANNELS, &to).await, 1);
    assert_eq!(c.row(Grantee::Role, &second_id).await.unwrap().1, two);
    c.finish().await;
}
