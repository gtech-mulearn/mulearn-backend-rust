//! Account routes (`register/…`): signup, the signup form's lists and place
//! search, and onboarding; and erasing one's own account
//! (`dashboard/profile/`).

mod delete;
mod discord;
mod lists;
mod lookups;
mod onboarding;
mod referral;
mod register;

/// The routes' prefix (under `/api/v1/`).
pub const R: &str = "register";
