//! Account routes (`register/…`): signup, the signup form's lists and place
//! search, and onboarding.

mod discord;
mod lists;
mod onboarding;
mod register;

/// The routes' prefix (under `/api/v1/`).
pub const R: &str = "register";
