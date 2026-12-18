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

use chrono::{Days, NaiveDate, NaiveDateTime};
use platform::pagination::{query_all, query_last};
use platform::search::like_contains;

use platform::sql::Arg;

/// `start_date`/`end_date` as Django's `parse_date` reads them: four-digit
/// year, one- or two-digit month and day. A well-formed but impossible date
/// (`2026-02-30`) is ignored like any other bad value (W1-B39: Django
/// answered 500).
///
/// ```
/// use events::filters::parse_date;
/// assert_eq!(parse_date("2026-1-5").map(|d| d.to_string()).as_deref(), Some("2026-01-05"));
/// assert_eq!(parse_date("2026-02-30"), None);
/// assert_eq!(parse_date("26-01-05"), None);
/// assert_eq!(parse_date("2026-01-05T00:00"), None);
/// ```
pub fn parse_date(text: &str) -> Option<NaiveDate> {
    let mut parts = text.split('-');
    let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
    let digits = |s: &str, lo: usize, hi: usize| (lo..=hi).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if parts.next().is_some() || !digits(y, 4, 4) || !digits(m, 1, 2) || !digits(d, 1, 2) {
        return None;
    }
    NaiveDate::from_ymd_opt(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?)
}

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

/// The `WHERE` terms for the list filters, besides lifecycle and visibility.
///
/// ```
/// use events::filters::conditions;
/// let now = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).unwrap().and_hms_opt(9, 0, 0).unwrap();
/// let mut args = Vec::new();
/// let terms = conditions(Some("status=upcoming&event_type=workshop&event_type=&end_date=2026-12-31"), now, true, &mut args);
/// assert_eq!(terms, ["(e.start_datetime > ?)", "e.end_datetime < ?", "e.is_featured = 1"]);
/// assert_eq!(args.len(), 2);
/// ```
pub fn conditions(raw: Option<&str>, now: NaiveDateTime, featured_only: bool, args: &mut Vec<Arg>) -> Vec<String> {
    let mut terms = Vec::new();
    let (upcoming, ongoing) = statuses(raw);
    let mut either = Vec::new();
    if upcoming {
        either.push("e.start_datetime > ?");
        args.push(Arg::Time(now));
    }
    if ongoing {
        either.push("(e.start_datetime <= ? AND e.end_datetime >= ?)");
        args.extend([Arg::Time(now), Arg::Time(now)]);
    }
    if !either.is_empty() {
        terms.push(format!("({})", either.join(" OR ")));
    }
    // `__date__gte` / `__date__lte` on UTC datetimes, written as ranges.
    if let Some(day) = last(raw, "start_date").as_deref().and_then(parse_date) {
        terms.push("e.start_datetime >= ?".to_owned());
        args.push(Arg::Time(day.and_time(chrono::NaiveTime::MIN)));
    }
    if let Some(day) = last(raw, "end_date").as_deref().and_then(parse_date)
        && let Some(next) = day.checked_add_days(Days::new(1))
    {
        terms.push("e.end_datetime < ?".to_owned());
        args.push(Arg::Time(next.and_time(chrono::NaiveTime::MIN)));
    }
    for (key, column) in [
        ("event_type", "e.event_type"),
        ("scope", "e.scope"),
        ("ig_id", "e.scope_ig_id"),
        ("campus_id", "e.scope_org_id"),
    ] {
        if let Some(v) = last(raw, key) {
            terms.push(format!("{column} = ?"));
            args.push(Arg::Str(v));
        }
    }
    if let Some(v) = last(raw, "cluster") {
        terms.push("e.organiser_ig_id IN (SELECT ig.id FROM interest_group ig WHERE ig.category = ?)".to_owned());
        args.push(Arg::Str(v));
    }
    if featured_only {
        terms.push("e.is_featured = 1".to_owned());
    } else if let Some(v) = last(raw, "is_featured") {
        terms.push("e.is_featured = ?".to_owned());
        args.push(Arg::Bool(v.to_lowercase() == "true"));
    }
    if let Some(v) = last(raw, "tags") {
        // Django's JSON `icontains`: both sides lowered, the JSON compared as text.
        terms.push("LOWER(e.tags) LIKE LOWER(?)".to_owned());
        args.push(Arg::Str(like_contains(&v)));
    }
    if let Some(v) = last(raw, "search") {
        terms.push("(e.title LIKE ? OR e.description LIKE ? OR e.venue_city LIKE ?)".to_owned());
        let p = like_contains(&v);
        args.extend([Arg::Str(p.clone()), Arg::Str(p.clone()), Arg::Str(p)]);
    }
    terms
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 18).unwrap().and_hms_opt(9, 0, 0).unwrap()
    }

    #[test]
    fn every_parameter_adds_one_term() {
        let mut args = Vec::new();
        let raw = "status=ongoing,upcoming&start_date=2026-12-01&end_date=2026-12-31&event_type=workshop&scope=global\
                   &ig_id=i&campus_id=c&cluster=maker&is_featured=TRUE&tags=AI&search=x";
        let terms = conditions(Some(raw), now(), false, &mut args);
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
        let mut args = Vec::new();
        let raw = "status=completed,&start_date=bad&end_date=&event_type=&cluster=&tags=&search=&is_featured=";
        assert_eq!(conditions(Some(raw), now(), false, &mut args).len(), 0);
        assert_eq!(args.len(), 0);
        assert_eq!(conditions(None, now(), true, &mut args), ["e.is_featured = 1"]);
    }

    proptest! {
        /// Placeholders and bound values always agree, whatever the query.
        #[test]
        fn placeholders_match_values(raw in "[a-z_=&%,0-9-]{0,80}", featured in any::<bool>()) {
            let mut args = Vec::new();
            let terms = conditions(Some(&raw), now(), featured, &mut args);
            let marks: usize = terms.iter().map(|t| t.matches('?').count()).sum();
            prop_assert_eq!(marks, args.len());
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
