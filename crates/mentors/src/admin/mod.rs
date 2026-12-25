//! The Admin's direct mentor routes: assignment and its revoke
//! ([`assign`], Django `AdminAssignMentorAPI`, mentor_views.py:1269-1405)
//! and deactivation ([`active`], Django admin_views.py).

pub mod active;
pub mod assign;
