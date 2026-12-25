//! The four shows that share the `media_content` table (`MediaContent.ContentType`).

use notify::dispatch::Kind;
use platform::pagination::SortMap;

/// One show: its routes, texts, search and sort fields and read columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Show {
    /// Office Hours: a session tagged with interest groups, with a poster.
    OfficeHours,
    /// Salt Mango Tree: an episode hosted at a campus, in a zone.
    SaltMangoTree,
    /// Inspiration Station Radio: an episode hosted at a campus, in a zone.
    InspirationStation,
    /// Grab Your Superpowers: a session with a speaker at a campus.
    GrabYourSuperpowers,
}

/// Columns of the Office Hours read serializer, in order.
const OFFICE_HOURS: &[&str] = &[
    "id",
    "title",
    "performer",
    "designation",
    "description",
    "date",
    "time",
    "link",
    "interest_groups",
    "poster_thumbnail",
    "status",
    "created_at",
    "updated_at",
];

/// Columns of the two episode read serializers, in order.
const EPISODE: &[&str] =
    &["id", "topic", "campus", "zone", "date", "time", "description", "link", "status", "created_at", "updated_at"];

/// Columns of the Grab Your Superpowers read serializer, in order.
const SUPERPOWERS: &[&str] = &[
    "id",
    "title",
    "date",
    "time",
    "description",
    "performer",
    "designation",
    "campus",
    "link",
    "status",
    "created_at",
    "updated_at",
];

/// `sort_fields` of Office Hours.
const SORT_OFFICE_HOURS: SortMap = SortMap(&[("date", &["mc.date"]), ("created_at", &["mc.created_at"])]);

/// `sort_fields` of the other three shows.
const SORT_CAMPUS: SortMap =
    SortMap(&[("date", &["mc.date"]), ("campus", &["mc.campus"]), ("created_at", &["mc.created_at"])]);

impl Show {
    /// Every show, in Django's order.
    pub const ALL: [Self; 4] =
        [Self::OfficeHours, Self::SaltMangoTree, Self::InspirationStation, Self::GrabYourSuperpowers];

    /// The route segment (`media-content/<slug>/`).
    ///
    /// ```
    /// assert_eq!(media_content::Show::GrabYourSuperpowers.slug(), "grab-your-superpowers");
    /// ```
    pub const fn slug(self) -> &'static str {
        match self {
            Self::OfficeHours => "office-hours",
            Self::SaltMangoTree => "salt-mango-tree",
            Self::InspirationStation => "inspiration-station",
            Self::GrabYourSuperpowers => "grab-your-superpowers",
        }
    }

    /// The stored `content_type`.
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::OfficeHours => "office_hours",
            Self::SaltMangoTree => "salt_mango_tree",
            Self::InspirationStation => "inspiration_station",
            Self::GrabYourSuperpowers => "grab_your_superpowers",
        }
    }

    /// The show of a stored or sent `content_type`, compared exactly.
    ///
    /// ```
    /// use media_content::Show;
    /// assert_eq!(Show::from_content_type("salt_mango_tree"), Some(Show::SaltMangoTree));
    /// assert_eq!(Show::from_content_type("Salt_Mango_Tree"), None);
    /// ```
    pub fn from_content_type(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.content_type() == text)
    }

    /// The noun of the show's messages ("Office Hours session").
    pub const fn label(self) -> &'static str {
        match self {
            Self::OfficeHours => "Office Hours session",
            Self::SaltMangoTree => "Salt Mango Tree episode",
            Self::InspirationStation => "Inspiration Station episode",
            Self::GrabYourSuperpowers => "Grab Your Superpowers session",
        }
    }

    /// `"<label> <verb>"`, Django's message for a record of this show.
    ///
    /// ```
    /// use media_content::Show;
    /// assert_eq!(Show::SaltMangoTree.says("not found."), "Salt Mango Tree episode not found.");
    /// ```
    pub fn says(self, verb: &str) -> String {
        format!("{} {verb}", self.label())
    }

    /// The notification type announcing a new record.
    pub const fn kind(self) -> Kind {
        match self {
            Self::OfficeHours => Kind::OfficeHoursAnnounced,
            Self::SaltMangoTree => Kind::SaltMangoTreeAnnounced,
            Self::InspirationStation => Kind::InspirationStationAnnounced,
            Self::GrabYourSuperpowers => Kind::GrabYourSuperpowersAnnounced,
        }
    }

    /// Announced to every user (`GLOBAL_ANNOUNCEMENT_TYPES`); Office Hours
    /// goes to its interest groups' learners.
    pub const fn is_global(self) -> bool {
        !matches!(self, Self::OfficeHours)
    }

    /// `search_fields`, as SQL columns.
    pub const fn search(self) -> &'static [&'static str] {
        match self {
            Self::OfficeHours => &["mc.title", "mc.performer", "mc.description"],
            Self::SaltMangoTree | Self::InspirationStation => &["mc.title", "mc.campus", "mc.description"],
            Self::GrabYourSuperpowers => &["mc.title", "mc.performer", "mc.campus", "mc.description"],
        }
    }

    /// `sort_fields`.
    pub const fn sort(self) -> SortMap {
        match self {
            Self::OfficeHours => SORT_OFFICE_HOURS,
            _ => SORT_CAMPUS,
        }
    }

    /// Lists take `?zone=` (`has_zone=True`).
    pub const fn has_zone(self) -> bool {
        matches!(self, Self::SaltMangoTree | Self::InspirationStation)
    }

    /// The read serializer's keys, in order: every answer's shape and the
    /// export's header.
    pub const fn columns(self) -> &'static [&'static str] {
        match self {
            Self::OfficeHours => OFFICE_HOURS,
            Self::SaltMangoTree | Self::InspirationStation => EPISODE,
            Self::GrabYourSuperpowers => SUPERPOWERS,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_show_round_trips_its_content_type_and_has_its_own_slug() {
        for show in Show::ALL {
            assert_eq!(Show::from_content_type(show.content_type()), Some(show));
            assert_eq!(show.slug().replace('-', "_"), show.content_type());
            assert_eq!(show.columns().first(), Some(&"id"));
            assert!(show.columns().contains(&"status"));
            assert_eq!(show.kind().entity_type(), Some("media_content"));
        }
        assert_eq!(Show::from_content_type(""), None);
    }

    #[test]
    fn only_office_hours_is_tagged_and_only_episodes_have_zones() {
        let global: Vec<bool> = Show::ALL.iter().map(|s| s.is_global()).collect();
        assert_eq!(global, [false, true, true, true]);
        let zones: Vec<bool> = Show::ALL.iter().map(|s| s.has_zone()).collect();
        assert_eq!(zones, [false, true, true, false]);
        assert_eq!(Show::OfficeHours.sort().order_by(Some("campus"), None), None);
        assert_eq!(
            Show::SaltMangoTree.sort().order_by(Some("-campus"), Some("mc.id")).unwrap(),
            "mc.campus DESC, mc.id ASC"
        );
        assert!(Show::GrabYourSuperpowers.search().contains(&"mc.performer"));
        assert!(!Show::SaltMangoTree.search().contains(&"mc.performer"));
    }

    #[test]
    fn labels_make_djangos_messages() {
        assert_eq!(Show::OfficeHours.says("created successfully."), "Office Hours session created successfully.");
        assert_eq!(Show::InspirationStation.says("retrieved."), "Inspiration Station episode retrieved.");
        assert_eq!(Show::GrabYourSuperpowers.says("deleted."), "Grab Your Superpowers session deleted.");
    }
}
