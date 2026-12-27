//! End-to-end tests of every migrated route: the real router and middleware
//! on a local throwaway MySQL database.
//!
//! Build the database from the local dev clone, then run with the backend
//! `.env` (database user and password only; the token key is a test key):
//!
//! ```sh
//! scripts/local_db.sh seeded mu_test 1 3000
//! MULEARN_RS_TEST_ENV_FILE=../mulearnbackend/.env cargo test -p server --test api
//! ```
//!
//! Without `MULEARN_RS_TEST_ENV_FILE` every test is skipped. The harness
//! refuses any host but 127.0.0.1/localhost and any database not named
//! `mu_test*`. Write tests each use their own users, so they run in parallel.

mod access;
mod accounts;
mod achievements;
mod admin;
mod calendar_dashboard;
mod calendar_events;
mod calendar_sessions;
mod campus;
mod capabilities;
mod catalog;
mod catalog_college_change;
mod catalog_colleges;
mod catalog_lists;
mod catalog_locations;
mod catalog_partners;
mod circles;
mod comics;
mod common;
mod companies;
mod concurrency;
mod donate;
mod email_verification;
mod events;
mod events_public;
mod extractors;
mod gone;
mod groups;
mod identity;
mod integrations;
mod interns;
mod leaderboard;
mod links;
mod media;
mod media_content;
mod mentors;
mod notify_feed;
mod notify_push;
mod notify_team;
mod openapi;
mod ops;
mod orgs;
mod permissions;
mod profile_home;
mod profile_read;
mod profile_share;
mod profile_write;
mod projects;
mod retired;
mod roles;
mod site_beat;
mod site_boards;
mod site_campus;
mod site_careers;
mod site_coupon;
mod site_enablers;
mod site_external;
mod site_igs;
mod site_jobs;
mod site_reads;
mod tasks_admin;
mod users;
mod vouchers;
mod wallet;
