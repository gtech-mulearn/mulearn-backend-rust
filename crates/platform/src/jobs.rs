//! Which job postings a learner can open: one rule for every crate that
//! lists or counts them (the public jobs list in `site::jobs`, the job count
//! on the learner home in `profile::home`).
//!
//! A posting is listed when it is `Active`, not deleted, of a `verified`
//! company, and not past `expires_at`. Django's daily task closes a posting
//! once `expires_at < now`; until it ran, Django still listed and counted it
//! (W1-B12). The comparisons run in SQL, so the column collation decides
//! them, as in Django.

/// `FROM company_jobs j JOIN company c`, as a literal for `concat!`.
macro_rules! from {
    () => {
        "FROM company_jobs j JOIN company c ON c.id = j.company_id"
    };
}

/// The listed rule over [`FROM`]'s aliases, as a literal for `concat!`.
macro_rules! listed {
    () => {
        "j.status = 'Active' AND j.is_deleted = 0 AND c.status = 'verified'
    AND (j.expires_at IS NULL OR j.expires_at >= ?)"
    };
}

/// `FROM` of listed postings: `company_jobs j` and its `company c`.
pub const FROM: &str = from!();

/// The rule a listed posting meets, over [`FROM`]'s aliases. Its one `?` is
/// the current UTC time.
pub const LISTED: &str = listed!();

/// The number of listed postings. Its one `?` is the current UTC time.
///
/// ```
/// assert!(platform::jobs::COUNT.starts_with("SELECT COUNT(*) FROM company_jobs j JOIN company c"));
/// assert!(platform::jobs::COUNT.ends_with(platform::jobs::LISTED));
/// assert_eq!(platform::jobs::COUNT.matches('?').count(), 1);
/// ```
pub const COUNT: &str = concat!("SELECT COUNT(*) ", from!(), " WHERE ", listed!());
