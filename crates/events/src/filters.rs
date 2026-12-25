//! Query parameters of the public event lists
//! (`_fully_public_events_queryset`, `api/dashboard/events/public_views.py`).
//!
//! | Parameter | Filter |
//! |---|---|
//! | `status` (repeatable, comma-separated) | `upcoming`: not started; `ongoing`: started, not ended. Others are ignored |
//! | `start_date`, `end_date` (`YYYY-MM-DD`) | starts on or after / ends on or before that UTC day; anything else is ignored |
//! | `event_type`, `scope`, `ig_id`, `campus_id` | equal to the event's type, scope, scope IG, scope organisation |
//! | `cluster` | the organising IG's category |
//! | `is_featured` | `true` (any case) or anything else for false; the featured route always filters featured |
//! | `tags` | the tag list contains the text (case-insensitive) |
//! | `search` | title, description or venue city contains the text |
//!
//! Empty values are ignored; for a repeated parameter (other than `status`)
//! the last value counts.

use chrono::{Days, NaiveDateTime};
use platform::pagination::{query_all, query_last};
use platform::search::like_contains;

use platform::sql::{Arg, Where};
use platform::time::parse_date;

/// The two `status` words that filter, from every `status` value.
///
/// ```
/// use events::filters::statuses;
/// assert_eq!(statuses(Some("status=Upcoming,%20x&status=ongoing")), (true, true));
/// assert_eq!(statuses(Some("status=completed")), (false, false));
/// ```
pub fn statuses(raw: Option<&str>) -> (bool, bool) {
    let words: Vec<String> = query_all(raw, "status")
        .iter()
        .flat_map(|v| v.split(',').map(|w| w.trim().to_lowercase()).collect::<Vec<_>>())
        .collect();
    (words.iter().any(|w| w == "upcoming"), words.iter().any(|w| w == "ongoing"))
}

fn last(raw: Option<&str>, key: &str) -> Option<String> {
    query_last(raw, key).filter(|v| !v.is_empty())
}

/// Adds the list filters' terms to `w` (lifecycle and visibility are the
/// caller's).
///
/// ```
/// use events::filters::conditions;
/// use platform::sql::Where;
/// let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).unwrap().and_hms_opt(9, 0, 0).unwrap();
/// let mut w = Where::default();
/// conditions(Some("status=upcoming&event_type=workshop&event_type=&end_date=2026-12-31"), now, true, &mut w);
/// assert_eq!(w.terms(), ["(e.start_datetime > ?)", "e.end_datetime < ?", "e.is_featured = 1"]);
/// assert_eq!(w.args().len(), 2);
/// ```
pub fn conditions(raw: Option<&str>, now: NaiveDateTime, featured_only: bool, w: &mut Where) {
    let (upcoming, ongoing) = statuses(raw);
    let mut either = Vec::new();
    let mut either_args = Vec::new();
    if upcoming {
        either.push("e.start_datetime > ?");
        either_args.push(Arg::Time(now));
    }
    if ongoing {
        either.push("(e.start_datetime <= ? AND e.end_datetime >= ?)");
        either_args.extend([Arg::Time(now), Arg::Time(now)]);
    }
    if !either.is_empty() {
        w.and(format!("({})", either.join(" OR ")), either_args);
    }
    shared(raw, featured_only, true, w);
    w.search(&["e.title", "e.description", "e.venue_city"], last(raw, "search").as_deref());
}

/// The filters of the dashboard lists (`_public_events_queryset`): the
/// public ones without `status`, `scope` and the search box (the caller's).
///
/// ```
/// use events::filters::dashboard;
/// use platform::sql::Where;
/// let mut w = Where::default();
/// dashboard(Some("status=upcoming&scope=ig&event_type=workshop&start_date=bad"), false, &mut w);
/// assert_eq!(w.terms(), ["e.event_type = ?"]);
/// ```
pub fn dashboard(raw: Option<&str>, featured_only: bool, w: &mut Where) {
    shared(raw, featured_only, false, w);
}

/// The filters both list families share; `scope` only when `with_scope`.
fn shared(raw: Option<&str>, featured_only: bool, with_scope: bool, w: &mut Where) {
    // `__date__gte` / `__date__lte` on UTC datetimes, written as ranges. A
    // well-formed but impossible date is ignored like any other (W1-B39).
    if let Some(day) = last(raw, "start_date").as_deref().and_then(parse_date) {
        w.and("e.start_datetime >= ?", [Arg::Time(day.and_time(chrono::NaiveTime::MIN))]);
    }
    if let Some(day) = last(raw, "end_date").as_deref().and_then(parse_date)
        && let Some(next) = day.checked_add_days(Days::new(1))
    {
        w.and("e.end_datetime < ?", [Arg::Time(next.and_time(chrono::NaiveTime::MIN))]);
    }
    for (key, column) in [
        ("event_type", "e.event_type"),
        ("scope", "e.scope"),
        ("ig_id", "e.scope_ig_id"),
        ("campus_id", "e.scope_org_id"),
    ] {
        if key == "scope" && !with_scope {
            continue;
        }
        if let Some(v) = last(raw, key) {
            w.and(format!("{column} = ?"), [Arg::Str(v)]);
        }
    }
    if let Some(v) = last(raw, "cluster") {
        w.and("e.organiser_ig_id IN (SELECT ig.id FROM interest_group ig WHERE ig.category = ?)", [Arg::Str(v)]);
    }
    if featured_only {
        w.and("e.is_featured = 1", []);
    } else if let Some(v) = last(raw, "is_featured") {
        w.and("e.is_featured = ?", [Arg::Bool(v.to_lowercase() == "true")]);
    }
    if let Some(v) = last(raw, "tags") {
        // Django's JSON `icontains`: both sides lowered, the JSON compared as text.
        w.and("LOWER(e.tags) LIKE LOWER(?)", [Arg::Str(like_contains(&v))]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use proptest::prelude::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 18).unwrap().and_hms_opt(9, 0, 0).unwrap()
    }

    fn filtered(raw: Option<&str>, featured_only: bool) -> Where {
        let mut w = Where::default();
        conditions(raw, now(), featured_only, &mut w);
        w
    }

    #[test]
    fn every_parameter_adds_one_term() {
        let raw = "status=ongoing,upcoming&start_date=2026-12-01&end_date=2026-12-31&event_type=workshop&scope=global\
                   &ig_id=i&campus_id=c&cluster=maker&is_featured=TRUE&tags=AI&search=x";
        let w = filtered(Some(raw), false);
        let (terms, args) = (w.terms(), w.args());
        assert_eq!(terms.len(), 11);
        assert_eq!(terms[0], "(e.start_datetime > ? OR (e.start_datetime <= ? AND e.end_datetime >= ?))");
        assert!(args.contains(&Arg::Bool(true)));
        assert!(args.contains(&Arg::Str("%AI%".into())));
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap().and_hms_opt(0, 0, 0).unwrap();
        assert!(args.contains(&Arg::Time(day(1))));
        assert_eq!(
            NaiveDate::from_ymd_opt(2027, 1, 1).unwrap().and_hms_opt(0, 0, 0).map(Arg::Time).as_ref(),
            args.get(4)
        );
    }

    #[test]
    fn empty_and_unknown_values_add_nothing() {
        let raw = "status=completed,&start_date=bad&end_date=&event_type=&cluster=&tags=&search=&is_featured=";
        assert_eq!(filtered(Some(raw), false), Where::default());
        assert_eq!(filtered(None, true).terms(), ["e.is_featured = 1"]);
    }

    proptest! {
        /// Placeholders and bound values always agree, whatever the query.
        #[test]
        fn placeholders_match_values(raw in "[a-z_=&%,0-9-]{0,80}", featured in any::<bool>()) {
            let w = filtered(Some(&raw), featured);
            let marks: usize = w.terms().iter().map(|t| t.matches('?').count()).sum();
            prop_assert_eq!(marks, w.args().len());
        }

        /// A parsed date always prints back as a valid ISO date.
        #[test]
        fn parsed_dates_are_real(y in 1000u32..9999, m in 0u32..14, d in 0u32..33) {
            let text = format!("{y}-{m}-{d}");
            if let Some(date) = parse_date(&text) {
                prop_assert_eq!(date, NaiveDate::from_ymd_opt(y as i32, m, d).unwrap());
            } else {
                prop_assert!(NaiveDate::from_ymd_opt(y as i32, m, d).is_none());
            }
        }
    }
}
