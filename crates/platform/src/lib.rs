//! Shared runtime for the μLearn Rust API.
//!
//! Domain crates (`leaderboard`, `profile`, `identity`) build on these pieces:
//!
//! * [`audit`]: rows in `system_action_log`, written inside the caller's transaction.
//! * [`celery`]: work handed to Django's Celery workers through its Redis broker.
//! * [`envelope`]: the `{hasError, statusCode, message, response}` JSON shape and [`envelope::ApiError`].
//! * [`token`] + [`auth`]: main-app access tokens, checked exactly like Django, and the [`auth::AuthUser`],
//!   [`auth::MaybeUser`] and [`auth::MaybeUserStrict`] extractors.
//! * [`permission`]: named permissions granted by verified roles (ADR 0021), and [`capability`]: Django's dynamic management grants.
//! * [`client_ip`] and [`throttle`]: the caller's address behind trusted proxies, and per-client limits;
//!   [`signed`]: short-lived tokens bound to a purpose and a subject.
//! * [`alumni`]: Django's alumni rule for a graduation year.
//! * [`form`]: request bodies and DRF's field rules; [`user_fields`]: the checks of a user's editable columns; [`py`]: Python's truthiness, `strip()`, `str()` and `repr()`.
//! * [`pagination`] and [`search`]: paging parameters and one accent-insensitive search rule; [`paged`]: a paged SQL list in two queries.
//! * [`openapi`]: the envelope schemas, shared refusals and base document every crate's OpenAPI description uses.
//! * [`sheet`]: `.xlsx` uploads read one cell at a time, and small workbooks written in memory.
//! * [`sheet_rows`]: import workbooks read as header-keyed rows within limits.
//! * [`db`], [`media`], [`ig_media`], [`password`], [`webhook`], [`time`]: MySQL pool, picture and image URLs,
//!   Django password hashes, Discord sync queue, datetime text; [`dateparse`]: Django's ISO date filters.
//! * [`qr`] and [`png`]: QR codes drawn as PNG images in memory; [`pdf`]: one-page PDF documents in memory.
//! * [`fcm`]: Firebase Cloud Messaging sends (HTTP v1), credentials read on first use.
//! * [`media_attach`], [`media_grants`] and [`media_worker`]: uploads through the media worker (ADR 0015):
//!   slots, signed grants, the worker link.
//! * [`wallet`]: the one writer of wallet karma, in the caller's transaction.
//! * [`http`], [`request_id`], [`browser`] and [`telemetry`]: request ids, CORS and security headers,
//!   deadlines, metrics, health probes, logs.
#![forbid(unsafe_code)]

pub mod alumni;
pub mod audit;
pub mod auth;
pub mod browser;
pub mod capability;
pub mod celery;
pub mod client_ip;
pub mod config;
pub mod csv_export;
pub mod dateparse;
pub mod db;
pub mod django_cache;
pub mod envelope;
pub mod fcm;
pub mod form;
pub mod http;
pub mod ig_limits;
pub mod ig_media;
pub mod in_use;
pub mod jobs;
pub mod json_text;
pub mod media;
pub mod media_attach;
pub mod media_grants;
pub mod media_worker;
pub mod memo;
pub mod openapi;
pub mod paged;
pub mod pagination;
pub mod password;
pub mod pdf;
pub mod permission;
pub mod png;
pub mod py;
pub mod qr;
pub mod request_id;
pub mod search;
pub mod sheet;
pub mod sheet_rows;
pub mod shutdown;
pub mod signed;
pub mod slug;
pub mod sql;
pub mod state;
pub mod telemetry;
pub mod throttle;
pub mod time;
pub mod token;
pub mod user_fields;
pub mod wallet;
pub mod webhook;

pub use envelope::{ApiError, ApiResult};
pub use state::Core;
