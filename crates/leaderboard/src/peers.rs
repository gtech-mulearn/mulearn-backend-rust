//! Wallet orderings for the profile rank of people who are not on the
//! student board.
//!
//! Django counted, on every profile view, the wallets "ahead" of the viewed
//! user with two or three range scans over the whole wallet table. The same
//! counts are binary searches over the sorted keys kept here, rebuilt with
//! the rest of the snapshot.
//!
//! A wallet is ahead of another when it has more karma, or the same karma
//! and a later `updated_at`, or both equal and an earlier `created_at`.

use std::cmp::Reverse;
use std::collections::HashSet;

use chrono::NaiveDateTime;

/// Sort key of one wallet: ascending order is "most ahead first".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WalletKey(Reverse<i64>, Reverse<NaiveDateTime>, NaiveDateTime);

impl WalletKey {
    /// Key of a wallet with this karma and these timestamps.
    pub fn new(karma: i64, updated_at: NaiveDateTime, created_at: NaiveDateTime) -> Self {
        Self(Reverse(karma), Reverse(updated_at), created_at)
    }
}

/// Wallet keys of one group, sorted.
#[derive(Debug, Default)]
pub struct PeerBoard {
    keys: Vec<WalletKey>,
}

impl PeerBoard {
    /// Sorts the keys.
    pub fn new(mut keys: Vec<WalletKey>) -> Self {
        keys.sort_unstable();
        Self { keys }
    }

    /// 1 + the number of wallets strictly ahead of `key`.
    ///
    /// ```
    /// use chrono::NaiveDate;
    /// use leaderboard::peers::{PeerBoard, WalletKey};
    /// let t = |d| NaiveDate::from_ymd_opt(2026, 1, d).unwrap().and_hms_opt(0, 0, 0).unwrap();
    /// let board = PeerBoard::new(vec![
    ///     WalletKey::new(10, t(1), t(1)),
    ///     WalletKey::new(50, t(1), t(1)),
    ///     WalletKey::new(10, t(5), t(1)),
    /// ]);
    /// assert_eq!(board.rank(WalletKey::new(50, t(1), t(1))), 1);
    /// assert_eq!(board.rank(WalletKey::new(10, t(1), t(1))), 3);
    /// assert_eq!(board.rank(WalletKey::new(99, t(1), t(1))), 1);
    /// ```
    pub fn rank(&self, key: WalletKey) -> u32 {
        self.keys.partition_point(|k| *k < key) as u32 + 1
    }

    /// Number of wallets in the group.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// True when the group is empty.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

/// One wallet as loaded for the peer boards.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct WalletRow {
    /// Owner.
    pub user_id: String,
    /// Karma.
    pub karma: i64,
    /// `wallet.updated_at`.
    pub updated_at: NaiveDateTime,
    /// `wallet.created_at`.
    pub created_at: NaiveDateTime,
}

/// The three rank groups of the profile page.
#[derive(Debug, Default)]
pub struct Peers {
    /// Wallets of users with a verified Mentor link.
    pub mentors: PeerBoard,
    /// Wallets of users with a verified Enabler link.
    pub enablers: PeerBoard,
    /// Wallets of users with no Mentor or Enabler link at all.
    pub others: PeerBoard,
}

/// Mentor/Enabler role links: `(user_id, title, verified)`.
pub type StaffLink = (String, String, bool);

impl Peers {
    /// Splits the wallets into the three groups.
    pub fn build(wallets: &[WalletRow], staff: &[StaffLink]) -> Self {
        let mut any_staff: HashSet<&str> = HashSet::new();
        let mut mentors: HashSet<&str> = HashSet::new();
        let mut enablers: HashSet<&str> = HashSet::new();
        for (user, title, verified) in staff {
            any_staff.insert(user);
            if *verified && title.eq_ignore_ascii_case("Mentor") {
                mentors.insert(user);
            }
            if *verified && title.eq_ignore_ascii_case("Enabler") {
                enablers.insert(user);
            }
        }
        let (mut m, mut e, mut o) = (Vec::new(), Vec::new(), Vec::with_capacity(wallets.len()));
        for w in wallets {
            let key = WalletKey::new(w.karma, w.updated_at, w.created_at);
            let id = w.user_id.as_str();
            if mentors.contains(id) {
                m.push(key);
            }
            if enablers.contains(id) {
                e.push(key);
            }
            if !any_staff.contains(id) {
                o.push(key);
            }
        }
        Self { mentors: PeerBoard::new(m), enablers: PeerBoard::new(e), others: PeerBoard::new(o) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn t(d: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 1, d).unwrap().and_hms_opt(0, 0, 0).unwrap()
    }

    fn w(id: &str, karma: i64) -> WalletRow {
        WalletRow { user_id: id.into(), karma, updated_at: t(1), created_at: t(1) }
    }

    #[test]
    fn groups_follow_the_role_links() {
        let wallets = [w("m", 5), w("e", 7), w("x", 9), w("u", 3), w("plain", 1)];
        let staff = vec![
            ("m".into(), "Mentor".into(), true),
            ("e".into(), "Enabler".into(), true),
            ("u".into(), "Mentor".into(), false),
        ];
        let p = Peers::build(&wallets, &staff);
        assert_eq!((p.mentors.len(), p.enablers.len(), p.others.len()), (1, 1, 2));
        assert_eq!(p.others.rank(WalletKey::new(1, t(1), t(1))), 2);
        assert!(!p.others.is_empty());
    }

    #[test]
    fn ties_break_on_updated_then_created() {
        let b = PeerBoard::new(vec![WalletKey::new(5, t(2), t(1)), WalletKey::new(5, t(1), t(1))]);
        assert_eq!(b.rank(WalletKey::new(5, t(1), t(1))), 2);
        assert_eq!(b.rank(WalletKey::new(5, t(1), t(3))), 3);
        assert_eq!(b.rank(WalletKey::new(5, t(3), t(1))), 1);
    }
}
