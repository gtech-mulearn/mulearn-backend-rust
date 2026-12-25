//! The meeting as a whole (`CircleMeetingLogCreateEditSerializer.validate`,
//! ser:330-408): the report, mode and recurrence rules, each failure one
//! `non_field_errors` message, the first that applies.
//!
//! What changed (W4-LC-4): an edit checks the stored meeting with the sent
//! fields laid over it, so a field left out keeps its value (Django
//! required `mode` and blanked an unsent recurrence or report text). An
//! unsent flag of a new meeting is false, as Django's checks read it (it
//! then stored the column default, true, with nothing behind it). An
//! online meeting keeps its platform, and an offline one its venue and
//! coordinates, unless the mode changes.

use chrono::NaiveDateTime;

use super::fields::{PLATFORMS, Sent};
use crate::access::Meeting;

/// The report text is missing.
pub const REPORT_REQUIRED: &str = "Report description is required when report is needed.";
/// An online meeting without a platform.
pub const PLATFORM_REQUIRED: &str =
    "platform is required for online meetings. Choices: Zoom, Google Meet, Microsoft Teams, Discord, Other";
/// An online meeting without a link.
pub const LINK_REQUIRED: &str = "meet_link (meeting URL) is required for online meetings.";
/// An offline meeting without a venue.
pub const PLACE_REQUIRED: &str = "meet_place (venue address) is required for offline meetings.";
/// An offline meeting without coordinates.
pub const COORDS_REQUIRED: &str = "coord_x (latitude) and coord_y (longitude) are required for offline meetings.";
/// Neither mode.
pub const MODE_INVALID: &str = "mode must be either \"online\" or \"offline\".";
/// A recurring meeting without its rule.
pub const RECURRENCE_REQUIRED: &str = "recurrence_type and recurrence are required for recurring meetings.";
/// An unknown recurrence type.
pub const BAD_RECURRENCE: &str = "Invalid recurrence_type. Valid values: ['weekly', 'monthly']";
/// A weekly day outside 1-7.
pub const BAD_WEEKDAY: &str = "recurrence must be between 1-7 for weekly meetings (day of week).";
/// A monthly day outside 1-28.
pub const BAD_MONTH_DAY: &str = "recurrence must be between 1-28 for monthly meetings (day of month).";

/// A meeting's stored columns, as a create or an edit leaves them.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// `title`.
    pub title: String,
    /// `description`.
    pub description: String,
    /// `online` or `offline`.
    pub mode: String,
    /// The venue, or the platform of an online meeting.
    pub meet_place: String,
    /// The link of an online meeting.
    pub meet_link: Option<String>,
    /// Latitude (0 online).
    pub coord_x: f64,
    /// Longitude (0 online).
    pub coord_y: f64,
    /// The start, UTC.
    pub meet_time: NaiveDateTime,
    /// Hours.
    pub duration: i32,
    /// Repeats.
    pub is_recurring: bool,
    /// `weekly` or `monthly`.
    pub recurrence_type: Option<String>,
    /// The day of the rule.
    pub recurrence: Option<i32>,
    /// Attendees report.
    pub is_report_needed: bool,
    /// What they report on.
    pub report_description: Option<String>,
}

/// Python's truthiness of an optional text.
fn some_text(v: Option<String>) -> Option<String> {
    v.filter(|t| !t.is_empty())
}

/// The meeting `s` makes of `stored` (a create when `None`), or the first
/// rule it breaks.
///
/// # Errors
/// The rule's message.
pub fn plan(s: Sent, stored: Option<&Meeting>) -> Result<Plan, &'static str> {
    let was = |mode: &str| stored.is_some_and(|m| m.mode == mode);
    let is_report_needed = s.is_report_needed.or(stored.map(|m| m.is_report_needed)).unwrap_or(false);
    let report = s.report_description.unwrap_or_else(|| stored.and_then(|m| m.report_description.clone()));
    let report_description = if is_report_needed { Some(some_text(report).ok_or(REPORT_REQUIRED)?) } else { None };
    let mode = s.mode.or_else(|| stored.map(|m| m.mode.clone())).unwrap_or_default();
    let (meet_place, meet_link, coord_x, coord_y) = match mode.as_str() {
        "online" => {
            let kept = stored
                .filter(|_| was("online"))
                .map(|m| m.meet_place.clone())
                .filter(|p| PLATFORMS.contains(&p.as_str()));
            let platform = some_text(s.platform.unwrap_or(kept)).ok_or(PLATFORM_REQUIRED)?;
            let link = some_text(s.meet_link.unwrap_or_else(|| stored.and_then(|m| m.meet_link.clone())));
            (platform, Some(link.ok_or(LINK_REQUIRED)?), 0.0, 0.0)
        }
        "offline" => {
            let kept = stored.filter(|_| was("offline"));
            let place = s.meet_place.unwrap_or_else(|| kept.map(|m| m.meet_place.clone()));
            let place = some_text(place).ok_or(PLACE_REQUIRED)?;
            let x = s.coord_x.unwrap_or_else(|| kept.map(|m| f64::from(m.coord_x)));
            let y = s.coord_y.unwrap_or_else(|| kept.map(|m| f64::from(m.coord_y)));
            let (Some(x), Some(y)) = (x, y) else { return Err(COORDS_REQUIRED) };
            (place, None, x, y)
        }
        _ => return Err(MODE_INVALID),
    };
    let is_recurring = s.is_recurring.or(stored.map(|m| m.is_recurring)).unwrap_or(false);
    let (recurrence_type, recurrence) = if is_recurring {
        let kind = some_text(s.recurrence_type.unwrap_or_else(|| stored.and_then(|m| m.recurrence_type.clone())));
        let day = s.recurrence.unwrap_or_else(|| stored.and_then(|m| m.recurrence)).filter(|d| *d != 0);
        let (Some(kind), Some(day)) = (kind, day) else { return Err(RECURRENCE_REQUIRED) };
        match kind.as_str() {
            "weekly" if !(1..=7).contains(&day) => return Err(BAD_WEEKDAY),
            "monthly" if !(1..=28).contains(&day) => return Err(BAD_MONTH_DAY),
            "weekly" | "monthly" => {}
            _ => return Err(BAD_RECURRENCE),
        }
        (Some(kind), Some(day))
    } else {
        (None, None)
    };
    Ok(Plan {
        title: s.title.or_else(|| stored.map(|m| m.title.clone())).unwrap_or_default(),
        description: s.description.or_else(|| stored.map(|m| m.description.clone())).unwrap_or_default(),
        mode,
        meet_place,
        meet_link,
        coord_x,
        coord_y,
        meet_time: s.meet_time.or(stored.map(|m| m.meet_time)).unwrap_or_default(),
        duration: s.duration.or(stored.map(|m| m.duration)).unwrap_or_default(),
        is_recurring,
        recurrence_type,
        recurrence,
        is_report_needed,
        report_description,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2027, 1, 1).and_then(|d| d.and_hms_opt(10, 0, 0)).unwrap()
    }

    fn online() -> Sent {
        Sent {
            title: Some("T".into()),
            description: Some("D".into()),
            mode: Some("online".into()),
            platform: Some(Some("Zoom".into())),
            meet_link: Some(Some("https://zoom.example/j".into())),
            meet_time: Some(at()),
            duration: Some(2),
            ..Sent::default()
        }
    }

    fn stored() -> Meeting {
        Meeting {
            id: "m".into(),
            circle_id: "c".into(),
            meet_code: "AB12CD".into(),
            title: "Old".into(),
            description: "Old D".into(),
            mode: "online".into(),
            is_report_needed: true,
            report_description: Some("Notes".into()),
            coord_x: 0.0,
            coord_y: 0.0,
            meet_place: "Discord".into(),
            meet_link: Some("https://discord.example/x".into()),
            meet_time: at(),
            duration: 3,
            is_report_submitted: false,
            is_approved: false,
            report_text: None,
            created_by: "u".into(),
            is_recurring: true,
            recurrence_type: Some("weekly".into()),
            recurrence: Some(2),
        }
    }

    #[test]
    fn a_new_online_meeting_stores_its_platform_as_the_place_and_no_coordinates() {
        let p = plan(Sent { coord_x: Some(Some(9.0)), ..online() }, None).unwrap();
        assert_eq!((p.meet_place.as_str(), p.coord_x, p.coord_y), ("Zoom", 0.0, 0.0));
        assert_eq!(p.meet_link.as_deref(), Some("https://zoom.example/j"));
        assert!(!p.is_recurring && !p.is_report_needed && p.report_description.is_none());
    }

    #[test]
    fn each_rule_has_its_message_in_djangos_order() {
        let r = |s: Sent| plan(s, None).unwrap_err();
        assert_eq!(r(Sent { is_report_needed: Some(true), ..online() }), REPORT_REQUIRED);
        assert_eq!(r(Sent { platform: Some(None), ..online() }), PLATFORM_REQUIRED);
        assert_eq!(r(Sent { meet_link: None, ..online() }), LINK_REQUIRED);
        assert_eq!(r(Sent { mode: Some("offline".into()), ..online() }), PLACE_REQUIRED);
        let offline = Sent { mode: Some("offline".into()), meet_place: Some(Some("Hall".into())), ..online() };
        assert_eq!(r(Sent { coord_x: Some(Some(1.0)), ..offline.clone() }), COORDS_REQUIRED);
        assert_eq!(r(Sent { mode: None, ..online() }), MODE_INVALID);
        let rec = |kind: &str, day| Sent {
            is_recurring: Some(true),
            recurrence_type: Some(Some(kind.into())),
            recurrence: Some(Some(day)),
            ..online()
        };
        assert_eq!(r(rec("weekly", 0)), RECURRENCE_REQUIRED);
        assert_eq!(r(rec("daily", 1)), BAD_RECURRENCE);
        assert_eq!(r(rec("weekly", 8)), BAD_WEEKDAY);
        assert_eq!(r(rec("monthly", 29)), BAD_MONTH_DAY);
        let p = plan(Sent { coord_x: Some(Some(1.0)), coord_y: Some(Some(2.0)), ..offline }, None).unwrap();
        assert_eq!((p.meet_place.as_str(), p.meet_link, p.coord_x, p.coord_y), ("Hall", None, 1.0, 2.0));
        assert_eq!(plan(rec("monthly", 28), None).unwrap().recurrence, Some(28));
    }

    #[test]
    fn an_edit_keeps_what_it_does_not_send() {
        let p = plan(Sent { title: Some("New".into()), ..Sent::default() }, Some(&stored())).unwrap();
        assert_eq!(p.title, "New");
        assert_eq!((p.description.as_str(), p.duration, p.meet_place.as_str()), ("Old D", 3, "Discord"));
        assert_eq!((p.recurrence_type.as_deref(), p.recurrence), (Some("weekly"), Some(2)));
        assert_eq!(p.report_description.as_deref(), Some("Notes"));
        let off = Sent { mode: Some("offline".into()), ..Sent::default() };
        assert_eq!(plan(off, Some(&stored())).unwrap_err(), PLACE_REQUIRED);
        let none = Sent { is_recurring: Some(false), is_report_needed: Some(false), ..Sent::default() };
        let p = plan(none, Some(&stored())).unwrap();
        assert_eq!((p.recurrence, p.report_description), (None, None));
    }
}
