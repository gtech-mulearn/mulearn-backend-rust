//! Community partners: the organisations shown on interest-group pages, and
//! their links to the groups (`api/dashboard/community_partner/`).
//!
//! | Route | Methods | Access |
//! |---|---|---|
//! | `dashboard/community-partner/` | GET | public: the paged list, `?ig_id=` for one group's |
//! | `dashboard/community-partner/` | POST | `community_partner.create` |
//! | `dashboard/community-partner/{id}/` | GET | public |
//! | `dashboard/community-partner/{id}/` | PATCH, DELETE | `community_partner.edit`, `community_partner.delete` |
//!
//! Reads take no login: Django skipped authentication on GET, so a token,
//! even a bad one, changes nothing. Writes are in [`write`].

mod access;
mod read;
mod write;

use std::collections::HashMap;

use axum::Router;
use axum::routing::get;
use chrono::NaiveDateTime;
use platform::sql::fetch_in;
use platform::time::drf_datetime;
use serde::Serialize;
use serde::ser::{SerializeMap, Serializer};

use sqlx::MySqlPool;

use crate::CatalogState;

/// The partner columns, in the read serializer's order, on `community_partner p`.
macro_rules! columns {
    () => {
        "p.id, p.name, p.logo_key, p.description, p.linkedin, p.github, p.website, p.instagram, p.created_at, p.updated_at"
    };
}
pub(crate) use columns;

/// One `community_partner` row.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Partner {
    id: String,
    name: String,
    logo_key: Option<String>,
    description: Option<String>,
    linkedin: Option<String>,
    github: Option<String>,
    website: Option<String>,
    instagram: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

/// A nullable text column of a [`Partner`] by name, borrowed with `&` or `&mut`.
macro_rules! text_column {
    ($partner:expr, $column:expr, $($borrow:tt)+) => {
        Some(match $column {
            "logo_key" => $($borrow)+ $partner.logo_key,
            "description" => $($borrow)+ $partner.description,
            "linkedin" => $($borrow)+ $partner.linkedin,
            "github" => $($borrow)+ $partner.github,
            "website" => $($borrow)+ $partner.website,
            "instagram" => $($borrow)+ $partner.instagram,
            _ => return None,
        })
    };
}

impl Partner {
    /// A nullable text column by name (the names [`write`] accepts).
    fn text(&self, column: &str) -> Option<&Option<String>> {
        text_column!(self, column, &)
    }

    /// The same column, to change it.
    fn text_mut(&mut self, column: &str) -> Option<&mut Option<String>> {
        text_column!(self, column, &mut)
    }
}

/// A linked group as the read serializer embeds it.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Group {
    #[serde(skip)]
    partner: String,
    id: String,
    name: String,
    code: String,
}

/// The groups linked to each of `partners`, by group id (Django's prefetch
/// order): one query for any number of partners.
async fn groups_of<'e, E>(executor: E, partners: &[&str]) -> sqlx::Result<HashMap<String, Vec<Group>>>
where
    E: sqlx::Executor<'e, Database = sqlx::MySql>,
{
    let groups: Vec<Group> = fetch_in(
        executor,
        "SELECT l.community_partner_id AS partner, g.id, g.name, g.code
         FROM ig_community_partner_link l JOIN interest_group g ON g.id = l.ig_id
         WHERE l.community_partner_id IN ({ids}) ORDER BY l.community_partner_id, l.ig_id",
        &[],
        partners,
    )
    .await?;
    let mut by_partner: HashMap<String, Vec<Group>> = HashMap::new();
    for group in groups {
        by_partner.entry(group.partner.clone()).or_default().push(group);
    }
    Ok(by_partner)
}

/// Writes the partner's own fields, in the serializers' order.
fn own_fields<M: SerializeMap>(p: &Partner, m: &mut M) -> Result<(), M::Error> {
    m.serialize_entry("id", &p.id)?;
    m.serialize_entry("name", &p.name)?;
    m.serialize_entry("logo_key", &p.logo_key)?;
    m.serialize_entry("description", &p.description)?;
    m.serialize_entry("linkedin", &p.linkedin)?;
    m.serialize_entry("github", &p.github)?;
    m.serialize_entry("website", &p.website)?;
    m.serialize_entry("instagram", &p.instagram)
}

/// A partner as the public IG page lists it: its own fields, without
/// groups or times.
pub struct Brief<'a>(pub &'a Partner);

impl Serialize for Brief<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(8))?;
        own_fields(self.0, &mut m)?;
        m.end()
    }
}

/// A partner with the group it is linked to.
#[derive(sqlx::FromRow)]
struct Linked {
    ig_id: String,
    #[sqlx(flatten)]
    partner: Partner,
}

/// The partners linked to each of `igs`, in the order they were linked: one
/// query for any number of groups.
///
/// # Errors
/// A failed query.
pub async fn of_igs(pool: &MySqlPool, igs: &[&str]) -> sqlx::Result<HashMap<String, Vec<Partner>>> {
    if igs.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<Linked> = fetch_in(
        pool,
        concat!(
            "SELECT l.ig_id, ",
            columns!(),
            " FROM ig_community_partner_link l JOIN community_partner p ON p.id = l.community_partner_id
             WHERE l.ig_id IN ({ids}) ORDER BY l.created_at, l.id"
        ),
        &[],
        igs,
    )
    .await?;
    let mut by_ig: HashMap<String, Vec<Partner>> = HashMap::new();
    for row in rows {
        by_ig.entry(row.ig_id).or_default().push(row.partner);
    }
    Ok(by_ig)
}

/// A partner as `CommunityPartnerReadSerializer` writes it.
struct Item<'a> {
    partner: &'a Partner,
    groups: &'a [Group],
}

impl Serialize for Item<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let p = self.partner;
        let mut m = s.serialize_map(Some(11))?;
        own_fields(p, &mut m)?;
        m.serialize_entry("interest_groups", self.groups)?;
        m.serialize_entry("created_at", &drf_datetime(p.created_at))?;
        m.serialize_entry("updated_at", &drf_datetime(p.updated_at))?;
        m.end()
    }
}

/// `partner` with its groups, as one item.
fn item<'a>(partner: &'a Partner, groups: &'a HashMap<String, Vec<Group>>) -> Item<'a> {
    Item { partner, groups: groups.get(&partner.id).map_or(&[], Vec::as_slice) }
}

/// The community-partner routes.
pub fn router() -> Router<CatalogState> {
    const P: &str = "/api/v1/dashboard/community-partner";
    Router::new()
        .route(&format!("{P}/"), get(read::list).post(write::create))
        .route(&format!("{P}/{{id}}/"), get(read::one).patch(write::edit).delete(write::remove))
}
