//! `DELETE institutes/delete/{org_code}/` (`InstitutionPostUpdateDeleteAPI.delete`),
//! for Admins.
//!
//! An organisation is deleted only while nothing uses it ([`USES`]): its
//! members, circles, tasks, karma logs, chapters, events, mentors and the
//! rest. Otherwise the answer names the uses ([ADR 0023](../../../../docs/adr/0023-location-delete-refused-while-in-use.md);
//! W3-ORG-8: Django deleted them all with it, and answered 500 while an
//! organisation request named it). Only its own `college` row ([`OWN`]) goes
//! with it. The row is locked first, so nothing starts using it between the
//! count and the delete. The delete and its audit row commit together
//! (W3-ORG-26); then the signup lists are read again and Discord hears of a
//! removed community.

use axum::extract::{Path, State};
use axum::response::Response;
use platform::audit::Action;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiError, ApiResult};
use platform::in_use::{self, Use};
use platform::permission::Permission;

use super::write;
use crate::OrgsState;
use crate::kind::OrgType;
use crate::trail::{self, About};

/// A delete done.
pub const DELETED: &str = "Organization deleted successfully";

/// An unknown code (Django's text).
///
/// ```
/// assert_eq!(orgs::institute::remove::unknown("cet"), "Org with code 'cet', does not exist");
/// ```
pub fn unknown(code: &str) -> String {
    format!("Org with code '{code}', does not exist")
}

/// Every column that names an organisation, with or without a foreign key,
/// but its own `college` row's.
pub const USES: [Use; 22] = [
    Use { label: "members", table: "user_organization_link", column: "org_id" },
    Use { label: "organisation requests", table: "unverified_organization", column: "org_id" },
    Use { label: "learning circles", table: "learning_circle", column: "org_id" },
    Use { label: "tasks", table: "task_list", column: "org_id" },
    Use { label: "karma logs", table: "org_karma_log", column: "org_id" },
    Use { label: "hackathons", table: "hackathon", column: "org_id" },
    Use { label: "IG chapters", table: "campus_ig_chapter", column: "org_id" },
    Use { label: "social links", table: "campus_social_link", column: "org_id" },
    Use { label: "showcases", table: "college_showcase", column: "org_id" },
    Use { label: "Discord links", table: "org_discord_link", column: "org_id" },
    Use { label: "Discord channels", table: "orgbot_channel", column: "org_id" },
    Use { label: "Discord tasks", table: "orgbot_tasks", column: "org_id" },
    Use { label: "enabler notes", table: "enabler_campus_note", column: "campus_id" },
    Use { label: "campus events", table: "events", column: "scope_org_id" },
    Use { label: "organised events", table: "events", column: "organiser_org_id" },
    Use { label: "opportunities", table: "ig_opportunity", column: "org_id" },
    Use { label: "mentors", table: "user_mentor", column: "org_id" },
    Use { label: "mentor applications", table: "mentor_application", column: "org_id" },
    Use { label: "problem statements", table: "problem_statement", column: "community_id" },
    Use { label: "launchpad links", table: "launchpad_user_college_link", column: "college_id" },
    Use { label: "companies", table: "company", column: "org_id" },
    Use { label: "collaboration invites", table: "company_collaboration", column: "target_org_id" },
];

/// The organisation's own rows, deleted with it (`ON DELETE CASCADE`).
pub const OWN: [(&str, &str); 1] = [("college", "org_id")];

/// `DELETE institutes/delete/{org_code}/`.
pub async fn delete(State(st): State<OrgsState>, user: AuthUser, Path(code): Path<String>) -> ApiResult<Response> {
    st.core.permissions.require(&user, Permission::OrgDelete).await?;
    let mut tx = st.core.pool.begin().await?;
    let org = write::lock(&mut tx, &code).await?.ok_or_else(|| ApiError::bad(unknown(&code)))?;
    let counts = in_use::count(&mut tx, &USES, &org.id).await?;
    if let Some(text) = in_use::refusal("organisation", &counts) {
        return Err(ApiError::bad(text));
    }
    sqlx::query("DELETE FROM organization WHERE id = ?").bind(&org.id).execute(&mut *tx).await?;
    let about = About { entity: write::ENTITY, id: &org.id, subject: None };
    trail::record(&mut tx, Action::OrgDelete, user.id(), about, Some(org.audited()), None).await?;
    tx.commit().await?;
    st.changed();
    if OrgType::parse(&org.org_type) == Some(OrgType::Community) {
        st.core.webhooks.general_update("community", "delete", &[&org.title]);
    }
    Ok(envelope::ok_message(DELETED))
}
