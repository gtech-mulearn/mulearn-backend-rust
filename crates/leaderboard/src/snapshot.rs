//! Ranked boards held in memory as columns (struct of arrays).
//!
//! Django ranked the whole board with a SQL window function on every paged
//! or searched request (2–5 s each on 50,000 users) and recomputed monthly
//! boards on cache misses with no stampede guard (75 s cold). Here one
//! background task rebuilds every board on a fixed interval and swaps the new
//! [`Snapshot`] in atomically; requests only read. Rank is the row index + 1.
//! Search scans one contiguous pre-folded buffer per board ([`Haystack`]);
//! the other columns are not touched until the page is cut.
//!
//! The rebuild also lists the profile-picture directory once (a `pic`
//! column per board) and serializes the four default top-20 responses, so
//! the busiest requests copy prepared bytes and no request touches a file.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use chrono::NaiveDateTime;
use platform::media::{MediaStore, Picture};
use sqlx::MySqlPool;

use crate::boards::TopBodies;
use crate::haystack::Haystack;
use crate::peers::Peers;
use crate::repo::{self, CollegeRow, StudentRow};

/// A ranked student board.
#[derive(Debug, Default)]
pub struct StudentBoard {
    /// `user.id` per row.
    pub ids: Vec<Box<str>>,
    /// `user.muid` per row.
    pub muids: Vec<Box<str>>,
    /// `user.full_name` per row.
    pub names: Vec<Box<str>>,
    /// Karma per row.
    pub karma: Vec<i64>,
    /// Index into [`Snapshot::institutions`] per row.
    pub institution: Vec<Option<u32>>,
    /// Folded `full_name` and `muid` of every row.
    pub search: Haystack,
    /// Whether the user had a profile picture when the board was built.
    pub pic: Vec<bool>,
    /// Row index of each user id.
    pub index: HashMap<Box<str>, u32>,
}

impl StudentBoard {
    /// Columns for ranked rows; `pictures` holds ids with a profile picture.
    pub fn build<S: std::hash::BuildHasher>(
        rows: Vec<StudentRow>,
        institutions: &Institutions,
        pictures: &HashSet<Box<str>, S>,
    ) -> Self {
        let n = rows.len();
        let mut b = Self {
            ids: Vec::with_capacity(n),
            muids: Vec::with_capacity(n),
            names: Vec::with_capacity(n),
            karma: Vec::with_capacity(n),
            institution: Vec::with_capacity(n),
            search: Haystack::default(),
            pic: Vec::with_capacity(n),
            index: HashMap::with_capacity(n),
        };
        for (i, r) in rows.into_iter().enumerate() {
            b.index.insert(r.id.clone().into_boxed_str(), i as u32);
            b.institution.push(institutions.of_user.get(r.id.as_str()).copied());
            b.pic.push(pictures.contains(r.id.as_str()));
            b.search.push(&[&r.full_name, &r.muid]);
            b.ids.push(r.id.into_boxed_str());
            b.muids.push(r.muid.into_boxed_str());
            b.names.push(r.full_name.into_boxed_str());
            b.karma.push(r.total_karma);
        }
        b
    }

    /// Number of ranked students.
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// True when nobody is ranked.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// 1-based rank of a user on this board.
    pub fn rank_of(&self, user_id: &str) -> Option<u32> {
        self.index.get(user_id).map(|i| i + 1)
    }
}

/// A ranked college board.
#[derive(Debug, Default)]
pub struct CollegeBoard {
    /// `organization.id` per row.
    pub ids: Vec<Box<str>>,
    /// `organization.code` per row.
    pub codes: Vec<Box<str>>,
    /// `organization.title` per row.
    pub titles: Vec<Box<str>>,
    /// Karma per row.
    pub karma: Vec<i64>,
    /// Members (all-time) or active students (monthly) per row.
    pub students: Vec<i64>,
    /// Folded `title` and `code` of every row.
    pub search: Haystack,
}

impl CollegeBoard {
    /// Columns for ranked rows.
    pub fn build(rows: Vec<CollegeRow>) -> Self {
        let mut b = Self::default();
        for r in rows {
            b.search.push(&[&r.title, &r.code]);
            b.ids.push(r.id.into_boxed_str());
            b.codes.push(r.code.into_boxed_str());
            b.titles.push(r.title.into_boxed_str());
            b.karma.push(r.total_karma);
            b.students.push(r.students);
        }
        b
    }

    /// Number of ranked colleges.
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// True when no college is ranked.
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }
}

/// Interned college titles for the `institution` column.
#[derive(Debug, Default)]
pub struct Institutions {
    /// Distinct titles.
    pub titles: Vec<Box<str>>,
    /// First college of each user, as an index into `titles`.
    pub of_user: HashMap<Box<str>, u32>,
}

impl Institutions {
    /// First college per user from `(user_id, title)` rows.
    pub fn build(rows: Vec<(String, String)>) -> Self {
        let mut by_title: HashMap<String, u32> = HashMap::new();
        let mut me = Self::default();
        for (user, title) in rows {
            if me.of_user.contains_key(user.as_str()) {
                continue;
            }
            let next = me.titles.len() as u32;
            let idx = *by_title.entry(title.clone()).or_insert_with(|| {
                me.titles.push(title.into_boxed_str());
                next
            });
            me.of_user.insert(user.into_boxed_str(), idx);
        }
        me
    }
}

/// Every board at one point in time.
#[derive(Debug, Default)]
pub struct Snapshot {
    /// `YYYY-MM` of the monthly boards.
    pub month: String,
    /// When the snapshot was built.
    pub built_at: Option<NaiveDateTime>,
    /// All-time students.
    pub students: StudentBoard,
    /// This month's students.
    pub students_monthly: StudentBoard,
    /// All-time colleges.
    pub colleges: CollegeBoard,
    /// This month's colleges.
    pub colleges_monthly: CollegeBoard,
    /// College titles for `institution`.
    pub institutions: Institutions,
    /// Every wallet's karma, ascending.
    pub wallet_karma: Vec<i64>,
    /// Users that are not suspended.
    pub active_users: i64,
    /// Rank groups for people who are not on the student board.
    pub peers: Peers,
    /// Serialized default (top 20) responses.
    pub top: TopBodies,
}

impl Snapshot {
    /// Runs every board query concurrently and builds the columns.
    pub async fn load(pool: &MySqlPool, media: &MediaStore, now: NaiveDateTime) -> anyhow::Result<Self> {
        let (start, end) = platform::time::month_range(now);
        let (students, monthly, colleges, colleges_monthly, firsts, wallets, staff, active_users) = tokio::try_join!(
            repo::students_all_time(pool),
            repo::students_monthly(pool, start, end),
            repo::colleges_all_time(pool),
            repo::colleges_monthly(pool, start, end),
            repo::first_colleges(pool),
            repo::wallets(pool),
            repo::staff_links(pool),
            repo::active_users(pool),
        )?;
        let media = media.clone();
        let built = tokio::task::spawn_blocking(move || {
            let pictures = media.list_ids(Picture::Profile).unwrap_or_else(|err| {
                tracing::warn!(error = %err, "profile picture directory unreadable; boards show no pictures");
                HashSet::new()
            });
            let institutions = Institutions::build(firsts);
            let peers = Peers::build(&wallets, &staff);
            let mut wallet_karma: Vec<i64> = wallets.iter().map(|w| w.karma).collect();
            wallet_karma.sort_unstable();
            let mut snap = Self {
                month: now.format("%Y-%m").to_string(),
                built_at: Some(now),
                students: StudentBoard::build(students, &institutions, &pictures),
                students_monthly: StudentBoard::build(monthly, &institutions, &pictures),
                colleges: CollegeBoard::build(colleges),
                colleges_monthly: CollegeBoard::build(colleges_monthly),
                institutions,
                wallet_karma,
                active_users,
                peers,
                top: TopBodies::default(),
            };
            snap.top = TopBodies::render(&snap, &media)?;
            anyhow::Ok(snap)
        })
        .await??;
        Ok(built)
    }

    /// Wallets with less karma than `karma` (binary search).
    ///
    /// ```
    /// let s = leaderboard::snapshot::Snapshot { wallet_karma: vec![0, 5, 5, 9], ..Default::default() };
    /// assert_eq!(s.wallets_below(5), 1);
    /// assert_eq!(s.wallets_below(10), 4);
    /// ```
    pub fn wallets_below(&self, karma: i64) -> usize {
        self.wallet_karma.partition_point(|k| *k < karma)
    }

    /// Title of an institution index.
    pub fn institution(&self, idx: Option<u32>) -> Option<&str> {
        idx.and_then(|i| self.institutions.titles.get(i as usize)).map(AsRef::as_ref)
    }
}

/// Shared pointer to the current snapshot.
pub type SharedSnapshot = Arc<Snapshot>;

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, name: &str, karma: i64) -> StudentRow {
        StudentRow { id: id.into(), muid: format!("{id}@mulearn"), full_name: name.into(), total_karma: karma }
    }

    #[test]
    fn institutions_take_the_first_link() {
        let inst = Institutions::build(vec![
            ("u1".into(), "B College".into()),
            ("u1".into(), "A College".into()),
            ("u2".into(), "B College".into()),
        ]);
        assert_eq!(inst.titles.len(), 1);
        assert_eq!(inst.of_user["u1"], inst.of_user["u2"]);
    }

    #[test]
    fn board_keeps_order_and_indexes_ranks() {
        let inst = Institutions::default();
        let pics: HashSet<Box<str>> = HashSet::from(["a".into()]);
        let b = StudentBoard::build(vec![row("b", "Bé", 9), row("a", "Ann", 9), row("c", "Cy", 1)], &inst, &pics);
        assert_eq!(b.pic, vec![false, true, false]);
        assert_eq!(b.rank_of("b"), Some(1));
        assert_eq!(b.rank_of("c"), Some(3));
        assert_eq!(b.rank_of("zz"), None);
        assert_eq!(b.search.matching(Some("BE")), vec![0]);
        assert_eq!(b.search.matching(Some("c@")), vec![2]);
        assert_eq!(b.len(), 3);
        assert!(!b.is_empty());
    }
}
