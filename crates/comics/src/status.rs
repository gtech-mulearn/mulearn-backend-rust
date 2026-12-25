//! The `draft`, `published` and `archived` states of comics and chapters
//! (Django `Comic.Status`, which chapters share).

/// Django's refusal of a `status` filter that is not a state.
pub const INVALID_STATUS: &str = "Invalid status. Allowed: draft, published, archived.";

/// A comic's or a chapter's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Being written; seen by its creator, editors and Admins only (H-Q8).
    Draft,
    /// Seen by everyone.
    Published,
    /// Put away; nothing in it can be edited.
    Archived,
}

impl Status {
    /// Every state, in Django's order.
    pub const ALL: [Self; 3] = [Self::Draft, Self::Published, Self::Archived];

    /// The stored value.
    ///
    /// ```
    /// assert_eq!(comics::status::Status::Archived.as_str(), "archived");
    /// ```
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Published => "published",
            Self::Archived => "archived",
        }
    }

    /// `text` as a state: exactly a stored value, as Django compares
    /// `Comic.Status.values`.
    ///
    /// ```
    /// use comics::status::Status;
    /// assert_eq!(Status::parse("published"), Some(Status::Published));
    /// assert_eq!(Status::parse("Published"), None);
    /// assert_eq!(Status::parse(""), None);
    /// ```
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == text)
    }

    /// A stored value as a state; anything else (never written by either
    /// side) reads as a draft, the state that shows the least.
    ///
    /// ```
    /// use comics::status::Status;
    /// assert_eq!(Status::stored("archived"), Status::Archived);
    /// assert_eq!(Status::stored("ARCHIVED"), Status::Archived);
    /// assert_eq!(Status::stored("odd"), Status::Draft);
    /// ```
    pub fn stored(text: &str) -> Self {
        Self::parse(&text.to_ascii_lowercase()).unwrap_or(Self::Draft)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_state_round_trips() {
        for s in Status::ALL {
            assert_eq!(Status::parse(s.as_str()), Some(s));
            assert_eq!(Status::stored(s.as_str()), s);
        }
    }

    #[test]
    fn the_refusal_names_every_state() {
        for s in Status::ALL {
            assert!(INVALID_STATUS.contains(s.as_str()));
        }
    }
}
