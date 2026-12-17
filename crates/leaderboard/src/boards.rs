//! Board views: the default top 20 and the paged/searched form.
//!
//! JSON shapes and key order match the Django responses:
//!
//! * students, top 20: `[{muid, full_name, total_karma, institution, profile_pic}]`
//! * students, paged: `{data: [{muid, full_name, total_karma, rank, institution, profile_pic}], pagination}`
//! * colleges, top 20: `[{id, code, title, total_karma, total_students}]`
//! * monthly colleges, top 20: `[{id, code, title, students, total_karma}]`
//! * colleges, paged: the same rows plus `rank`.
//!
//! Rank is always the position on the whole board, before search.
//! Picture URLs come from the snapshot's `pic` column, so building a page
//! does no I/O.

use bytes::Bytes;
use platform::envelope;
use platform::media::{MediaStore, Picture};
use platform::pagination::{PageQuery, Pagination, page_window};
use serde::Serialize;

use crate::snapshot::{CollegeBoard, Snapshot, StudentBoard};

/// Rows in the default (unpaged) response.
pub const TOP: usize = 20;

/// A student row.
#[derive(Debug, Serialize, PartialEq)]
pub struct StudentOut<'a> {
    /// muid
    pub muid: &'a str,
    /// full name
    pub full_name: &'a str,
    /// karma on this board
    pub total_karma: i64,
    /// 1-based rank (paged form only)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rank: Option<u32>,
    /// first college title
    pub institution: Option<&'a str>,
    /// picture URL if uploaded
    pub profile_pic: Option<String>,
}

/// A college row; `kind` decides the key names.
#[derive(Debug, PartialEq)]
pub struct CollegeOut<'a> {
    id: &'a str,
    code: &'a str,
    title: &'a str,
    total_karma: i64,
    students: i64,
    rank: Option<u32>,
    monthly: bool,
}

impl Serialize for CollegeOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("id", self.id)?;
        m.serialize_entry("code", self.code)?;
        m.serialize_entry("title", self.title)?;
        if self.monthly {
            m.serialize_entry("students", &self.students)?;
            m.serialize_entry("total_karma", &self.total_karma)?;
        } else {
            m.serialize_entry("total_karma", &self.total_karma)?;
            m.serialize_entry("total_students", &self.students)?;
        }
        if let Some(rank) = self.rank {
            m.serialize_entry("rank", &rank)?;
        }
        m.end()
    }
}

/// `{data, pagination}`.
#[derive(Debug, Serialize)]
pub struct Paged<T> {
    /// Rows of this page.
    pub data: Vec<T>,
    /// Page info.
    pub pagination: Pagination,
}

fn student_rows<'a>(
    snap: &'a Snapshot,
    board: &'a StudentBoard,
    idx: impl Iterator<Item = u32>,
    ranked: bool,
    media: &MediaStore,
) -> Vec<StudentOut<'a>> {
    idx.map(|i| {
        let i = i as usize;
        StudentOut {
            muid: &board.muids[i],
            full_name: &board.names[i],
            total_karma: board.karma[i],
            rank: ranked.then_some(i as u32 + 1),
            institution: snap.institution(board.institution[i]),
            profile_pic: board.pic[i].then(|| media.url(Picture::Profile, &board.ids[i])),
        }
    })
    .collect()
}

/// The default student response (first 20, no rank).
pub fn students_top<'a>(snap: &'a Snapshot, board: &'a StudentBoard, media: &MediaStore) -> Vec<StudentOut<'a>> {
    student_rows(snap, board, 0..board.len().min(TOP) as u32, false, media)
}

/// A searched and paged student response.
pub fn students_page<'a>(
    snap: &'a Snapshot,
    board: &'a StudentBoard,
    q: &PageQuery,
    media: &MediaStore,
) -> Paged<StudentOut<'a>> {
    let hits = board.search.matching(q.search.as_deref());
    let (range, pagination) = page_window(hits.len(), q);
    let data = student_rows(snap, board, hits[range].iter().copied(), true, media);
    Paged { data, pagination }
}

fn college_row(board: &CollegeBoard, i: usize, ranked: bool, monthly: bool) -> CollegeOut<'_> {
    CollegeOut {
        id: &board.ids[i],
        code: &board.codes[i],
        title: &board.titles[i],
        total_karma: board.karma[i],
        students: board.students[i],
        rank: ranked.then_some(i as u32 + 1),
        monthly,
    }
}

/// The default college response (first 20, no rank).
pub fn colleges_top(board: &CollegeBoard, monthly: bool) -> Vec<CollegeOut<'_>> {
    (0..board.len().min(TOP)).map(|i| college_row(board, i, false, monthly)).collect()
}

/// The four default responses, serialized once per snapshot.
#[derive(Debug, Default)]
pub struct TopBodies {
    /// `students/`
    pub students: Bytes,
    /// `students-monthly/`
    pub students_monthly: Bytes,
    /// `college/`
    pub colleges: Bytes,
    /// `college-monthly/`
    pub colleges_monthly: Bytes,
}

impl TopBodies {
    /// Serializes the default responses of `snap`.
    ///
    /// # Errors
    /// Only if serialization fails.
    pub fn render(snap: &Snapshot, media: &MediaStore) -> serde_json::Result<Self> {
        Ok(Self {
            students: envelope::success_bytes(&students_top(snap, &snap.students, media))?,
            students_monthly: envelope::success_bytes(&students_top(snap, &snap.students_monthly, media))?,
            colleges: envelope::success_bytes(&colleges_top(&snap.colleges, false))?,
            colleges_monthly: envelope::success_bytes(&colleges_top(&snap.colleges_monthly, true))?,
        })
    }
}

/// A searched and paged college response (search on title and code).
pub fn colleges_page<'a>(board: &'a CollegeBoard, q: &PageQuery, monthly: bool) -> Paged<CollegeOut<'a>> {
    let hits = board.search.matching(q.search.as_deref());
    let (range, pagination) = page_window(hits.len(), q);
    let data = hits[range].iter().map(|&i| college_row(board, i as usize, true, monthly)).collect();
    Paged { data, pagination }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(v: &[&str]) -> Vec<Box<str>> {
        v.iter().map(|s| (*s).into()).collect()
    }

    #[test]
    fn student_rows_use_the_picture_column_and_top_bodies_match() {
        use crate::repo::StudentRow;
        use crate::snapshot::Institutions;
        use std::collections::HashSet;
        let rows = (0..25)
            .map(|i| StudentRow {
                id: format!("u{i}"),
                muid: format!("m{i}@mulearn"),
                full_name: format!("N{i}"),
                total_karma: 100 - i,
            })
            .collect();
        let inst = Institutions::build(vec![("u0".into(), "CET".into())]);
        let pics: HashSet<Box<str>> = HashSet::from(["u1".into()]);
        let students = StudentBoard::build(rows, &inst, &pics);
        let snap = Snapshot { students, institutions: inst, ..Default::default() };
        let media = MediaStore::new("/nonexistent", "http://b");
        let top = students_top(&snap, &snap.students, &media);
        assert_eq!(top.len(), TOP);
        assert_eq!(top[0].institution, Some("CET"));
        assert_eq!(top[0].profile_pic, None);
        assert_eq!(top[1].profile_pic.as_deref(), Some("http://b/muback-media/user/profile/u1.png"));
        let page = students_page(&snap, &snap.students, &PageQuery::parse(Some("pageIndex=2&perPage=10")), &media);
        assert_eq!(page.data.iter().map(|r| r.rank).collect::<Vec<_>>(), (11..=20).map(Some).collect::<Vec<_>>());
        let bodies = TopBodies::render(&snap, &media).unwrap();
        assert_eq!(bodies.students, envelope::success_bytes(&top).unwrap());
        assert_eq!(
            &bodies.colleges[..],
            br#"{"hasError":false,"statusCode":200,"message":{"general":[]},"response":[]}"#
        );
    }

    #[test]
    fn college_keys_follow_django() {
        let b = CollegeBoard {
            ids: keys(&["o1"]),
            codes: keys(&["CE1"]),
            titles: keys(&["T"]),
            karma: vec![5],
            students: vec![2],
            search: {
                let mut h = crate::haystack::Haystack::default();
                h.push(&["T", "CE1"]);
                h
            },
        };
        let all = serde_json::to_string(&colleges_top(&b, false)).unwrap();
        assert_eq!(all, r#"[{"id":"o1","code":"CE1","title":"T","total_karma":5,"total_students":2}]"#);
        let monthly =
            serde_json::to_string(&colleges_page(&b, &PageQuery::parse(Some("search=ce")), true).data).unwrap();
        assert_eq!(monthly, r#"[{"id":"o1","code":"CE1","title":"T","students":2,"total_karma":5,"rank":1}]"#);
    }
}
