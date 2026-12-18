//! Who sees a meeting link, the mentor name and the mentee count, on rows
//! the seed does not have (a requester, co-mentors, ids in other cases).

use super::*;
use chrono::NaiveDate;

fn row(created_by: &str, requested_by: Option<&str>) -> Row {
    let at = NaiveDate::from_ymd_opt(2026, 1, 5).unwrap().and_hms_opt(10, 0, 0).unwrap();
    Row {
        id: "s1".into(),
        title: "Intro".into(),
        description: None,
        mode: "ONLINE".into(),
        starts_at: at,
        ends_at: at + chrono::Duration::hours(1),
        status: "SCHEDULED".into(),
        meeting_link: Some("https://meet.test/x".into()),
        venue: None,
        created_by: created_by.into(),
        requested_by: requested_by.map(Into::into),
        creator_name: Some("Creator".into()),
    }
}

fn link(id: &str, user: &str, role: &str, name: &str) -> Link {
    Link {
        session_id: "S1".into(),
        id: id.into(),
        user_id: user.into(),
        participant_role: role.into(),
        full_name: name.into(),
    }
}

fn shown(s: &Session, viewer: &str) -> bool {
    s.item(&Links::Of(norm(viewer))).meeting_link.is_some()
}

#[test]
fn creator_requester_and_every_participant_see_the_link() {
    let links = [link("l2", "Mentee-1", "MENTEE", "M1"), link("l1", "co-1", "CO_MENTOR", "Co")];
    let s = session(row("Creator-1", Some("req-1")), Some(&links));
    for viewer in ["creator-1", " CREATOR-1 ", "REQ-1", "mentee-1", "Co-1"] {
        assert!(shown(&s, viewer), "{viewer}");
    }
    assert!(!shown(&s, "someone-else"));
    assert!(!shown(&s, ""));
    assert!(s.item(&Links::None).meeting_link.is_none());
    assert!(s.item(&Links::All).meeting_link.is_some());
}

#[test]
fn without_a_requester_nobody_matches_by_an_empty_id() {
    let s = session(row("c", None), None);
    assert_eq!(s.members, ["c"]);
    assert!(!shown(&s, " "));
}

#[test]
fn mentor_name_is_the_lowest_mentor_link_else_the_creator() {
    let links = [
        link("b", "u2", "MENTOR", "Second"),
        link("a", "u1", "MENTOR", "First"),
        link("0", "u3", "CO_MENTOR", "Co"),
        link("c", "u4", "MENTEE", "Mentee"),
    ];
    let s = session(row("c", None), Some(&links));
    assert_eq!(s.mentor_name.as_deref(), Some("First"));
    assert_eq!(s.mentee_count, 1, "co-mentors are not mentees");

    let only_mentees = [link("a", "u4", "MENTEE", "Mentee")];
    let s = session(row("c", None), Some(&only_mentees));
    assert_eq!(s.mentor_name.as_deref(), Some("Creator"));
    let item = serde_json::to_value(s.item(&Links::None)).unwrap();
    assert_eq!(item["starts_at"], "2026-01-05T10:00:00Z");
    assert_eq!(item["meeting_link"], serde_json::Value::Null);
}

#[test]
fn weight_grows_with_the_text() {
    let small = session(row("c", None), None);
    let mut big = session(row("c", None), None);
    big.description = Some("x".repeat(10_000));
    assert!(big.weight() > small.weight() + 9_000);
}
