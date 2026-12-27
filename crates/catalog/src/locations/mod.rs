//! The admin location pages: countries, states, zones and districts
//! (`location_views.py::{Country,State,Zone,District}DataAPI`).
//!
//! | Route | Methods | Permission |
//! |---|---|---|
//! | `dashboard/location/{level}/` | GET (paged list), POST | `location.view`, `location.create` |
//! | `dashboard/location/{level}/{id}/` | GET, PATCH, DELETE | `location.view`, `location.edit`, `location.delete` |
//!
//! `{level}` is `countries`, `states`, `zones` or `districts`. The other
//! method and path pairs answer 405 (W1-B2: Django answered 500). One
//! [`Level`] describes each table, so the four levels share every handler,
//! and each level's SQL is built once from it ([`Sql`]).

pub mod read;
pub mod write;

use std::sync::LazyLock;

use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::http::HeaderMap;
use axum::routing::get;
use bytes::Bytes;
use platform::auth::AuthUser;
use platform::paged::List;
use platform::pagination::SortMap;

use crate::CatalogState;

/// One level of the location tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// `country`.
    Country,
    /// `state`, in a country.
    State,
    /// `zone`, in a state.
    Zone,
    /// `district`, in a zone.
    District,
}

/// A column holding a location's id. A location is not deleted while any
/// row refers to it ([ADR 0023](../../../../docs/adr/0023-location-delete-refused-while-in-use.md)).
#[derive(Debug, PartialEq, Eq)]
pub struct Reference {
    /// The referring table.
    pub table: &'static str,
    /// Its column.
    pub column: &'static str,
    /// What its rows are, in the refusal message.
    pub label: &'static str,
}

const fn uses(table: &'static str, column: &'static str, label: &'static str) -> Reference {
    Reference { table, column, label }
}

/// The columns that refer to each level.
const COUNTRY_USES: &[Reference] = &[
    uses("state", "country_id", "states"),
    uses("user_partner", "country_id", "partners"),
    uses("company", "country_id", "companies"),
];
const STATE_USES: &[Reference] = &[
    uses("zone", "state_id", "zones"),
    uses("user_partner", "state_id", "partners"),
    uses("company", "state_id", "companies"),
];
const ZONE_USES: &[Reference] = &[uses("district", "zone_id", "districts")];
const DISTRICT_USES: &[Reference] = &[
    uses("organization", "district_id", "organizations"),
    uses("user", "district_id", "users"),
    uses("hackathon", "district_id", "hackathons"),
    uses("user_partner", "district_id", "partners"),
    uses("company", "district_id", "companies"),
];

/// `sort_fields` of each view, by level.
const COUNTRY_SORT: SortMap = SortMap(&[
    ("label", &["c.name"]),
    ("created_by", &["cu.full_name"]),
    ("created_at", &["c.created_at"]),
    ("updated_by", &["uu.full_name"]),
    ("updated_at", &["c.updated_at"]),
]);
const STATE_SORT: SortMap = SortMap(&[
    ("label", &["s.name"]),
    ("country", &["c.name"]),
    ("created_by", &["cu.full_name"]),
    ("created_at", &["s.created_at"]),
    ("updated_by", &["uu.full_name"]),
    ("updated_at", &["s.updated_at"]),
]);
const ZONE_SORT: SortMap = SortMap(&[
    ("label", &["z.name"]),
    ("state", &["s.name"]),
    ("country", &["c.name"]),
    ("created_by", &["cu.full_name"]),
    ("created_at", &["z.created_at"]),
    ("updated_by", &["uu.full_name"]),
    ("updated_at", &["z.updated_at"]),
]);
const DISTRICT_SORT: SortMap = SortMap(&[
    ("label", &["d.name"]),
    ("zone", &["z.name"]),
    ("state", &["s.name"]),
    ("country", &["c.name"]),
    ("created_by", &["cu.full_name"]),
    ("created_at", &["d.created_at"]),
    ("updated_by", &["uu.full_name"]),
    ("updated_at", &["d.updated_at"]),
]);

impl Level {
    /// Every level, top first.
    pub const ALL: [Self; 4] = [Self::Country, Self::State, Self::Zone, Self::District];

    /// The URL segment.
    pub const fn path(self) -> &'static str {
        match self {
            Self::Country => "countries",
            Self::State => "states",
            Self::Zone => "zones",
            Self::District => "districts",
        }
    }

    /// The table, also the lower-case name: an ancestor's key in a row, the
    /// parent field of a write, the stem of `{table}_id`.
    pub const fn table(self) -> &'static str {
        match self {
            Self::Country => "country",
            Self::State => "state",
            Self::Zone => "zone",
            Self::District => "district",
        }
    }

    /// The name in messages.
    pub const fn entity(self) -> &'static str {
        match self {
            Self::Country => "Country",
            Self::State => "State",
            Self::Zone => "Zone",
            Self::District => "District",
        }
    }

    /// The level above.
    pub const fn parent(self) -> Option<Self> {
        match self {
            Self::Country => None,
            Self::State => Some(Self::Country),
            Self::Zone => Some(Self::State),
            Self::District => Some(Self::Zone),
        }
    }

    /// The levels above, top first: the names a row shows after `value`.
    pub const fn ancestors(self) -> &'static [Self] {
        match self {
            Self::Country => &[],
            Self::State => &[Self::Country],
            Self::Zone => &[Self::Country, Self::State],
            Self::District => &[Self::Country, Self::State, Self::Zone],
        }
    }

    /// The levels above whose names `search` matches, as Django's views list
    /// them: the district list leaves out the country.
    const fn searched(self) -> &'static [Self] {
        match self {
            Self::Country => &[],
            Self::State => &[Self::Country],
            Self::Zone => &[Self::State, Self::Country],
            Self::District => &[Self::Zone, Self::State],
        }
    }

    const fn alias(self) -> &'static str {
        match self {
            Self::Country => "c",
            Self::State => "s",
            Self::Zone => "z",
            Self::District => "d",
        }
    }

    const fn sort(self) -> SortMap {
        match self {
            Self::Country => COUNTRY_SORT,
            Self::State => STATE_SORT,
            Self::Zone => ZONE_SORT,
            Self::District => DISTRICT_SORT,
        }
    }

    /// Every column that refers to a row of this level: the foreign keys on
    /// `mu_dev` (ADR 0023) and `company`'s columns, which have foreign keys
    /// in db-scripts' `latest.sql` but none on `mu_dev`.
    pub const fn references(self) -> &'static [Reference] {
        match self {
            Self::Country => COUNTRY_USES,
            Self::State => STATE_USES,
            Self::Zone => ZONE_USES,
            Self::District => DISTRICT_USES,
        }
    }

    /// This level's SQL.
    fn sql(self) -> &'static Sql {
        &SQL[self as usize]
    }

    /// The paged list.
    fn list(self) -> List<'static> {
        let sql = self.sql();
        List {
            count_from: &sql.from,
            select: &sql.select,
            sort: self.sort(),
            tiebreak: &sql.tiebreak,
            default_order: &sql.default_order,
        }
    }
}

/// One level's SQL texts. Every name in them comes from [`Level`], never
/// from a request.
struct Sql {
    /// `FROM` the level, its ancestors and both users.
    from: String,
    /// The columns of a row, then `from`.
    select: String,
    /// One row by id.
    one: String,
    /// The columns `search` matches.
    searched: Vec<String>,
    /// The id, Django's `pk` tiebreak.
    tiebreak: String,
    /// By id, as Django's paginator orders a list without `sortBy`.
    default_order: String,
    /// Locks one row: id, name, parent id, creator.
    lock: String,
    /// Adds a row: id, name, parent id (below countries), user, user.
    insert: String,
    /// Edits a row: name, parent id (below countries), user, id. A null
    /// keeps the value.
    update: String,
    /// Deletes a row by id.
    delete: String,
    /// The number of rows of each [`Reference`], the id bound once each.
    uses: String,
}

static SQL: LazyLock<[Sql; 4]> = LazyLock::new(|| Level::ALL.map(Sql::of));

impl Sql {
    fn of(level: Level) -> Self {
        let (table, a) = (level.table(), level.alias());
        let mut joins = vec![format!("FROM `{table}` {a}")];
        let mut child = level;
        while let Some(parent) = child.parent() {
            let (p, pt) = (parent.alias(), parent.table());
            joins.push(format!("JOIN `{pt}` {p} ON {p}.id = {}.{pt}_id", child.alias()));
            child = parent;
        }
        joins.push(format!("JOIN `user` cu ON cu.id = {a}.created_by JOIN `user` uu ON uu.id = {a}.updated_by"));
        let from = joins.join(" ");
        let names = level
            .ancestors()
            .iter()
            .map(|l| format!(", {}.name AS {}", l.alias(), l.table()))
            .collect::<Vec<_>>()
            .concat();
        let select = format!(
            "SELECT {a}.name AS label, {a}.id AS value{names}, {a}.created_at, {a}.updated_at,
                    cu.full_name AS created_by, uu.full_name AS updated_by {from}"
        );
        let mut searched = vec![format!("{a}.name")];
        searched.extend(level.searched().iter().map(|l| format!("{}.name", l.alias())));
        searched.extend(["cu.full_name".to_owned(), "uu.full_name".to_owned()]);
        let parent_column = level.parent().map(|p| format!("{}_id", p.table()));
        let (insert, update) = match &parent_column {
            Some(col) => (
                format!(
                    "INSERT INTO `{table}` (id, name, {col}, updated_by, updated_at, created_by, created_at)
                     VALUES (?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())"
                ),
                format!(
                    "UPDATE `{table}` SET name = COALESCE(?, name), {col} = COALESCE(?, {col}),
                     updated_by = ?, updated_at = UTC_TIMESTAMP() WHERE id = ?"
                ),
            ),
            None => (
                format!(
                    "INSERT INTO `{table}` (id, name, updated_by, updated_at, created_by, created_at)
                     VALUES (?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())"
                ),
                format!(
                    "UPDATE `{table}` SET name = COALESCE(?, name), updated_by = ?, updated_at = UTC_TIMESTAMP()
                     WHERE id = ?"
                ),
            ),
        };
        let parent = parent_column.unwrap_or_else(|| "CAST(NULL AS CHAR)".to_owned());
        let counts: Vec<String> = level
            .references()
            .iter()
            .map(|r| format!("(SELECT COUNT(*) FROM `{}` WHERE `{}` = ?)", r.table, r.column))
            .collect();
        Self {
            one: format!("{select} WHERE {a}.id = ?"),
            select,
            from,
            searched,
            tiebreak: format!("{a}.id"),
            default_order: format!("{a}.id ASC"),
            lock: format!("SELECT id, name, {parent} AS parent, created_by FROM `{table}` WHERE id = ? FOR UPDATE"),
            insert,
            update,
            delete: format!("DELETE FROM `{table}` WHERE id = ?"),
            uses: format!("SELECT {}", counts.join(", ")),
        }
    }
}

/// The eight location routes.
pub fn router() -> Router<CatalogState> {
    const L: &str = "/api/v1/dashboard/location";
    let mut router = Router::new();
    for level in Level::ALL {
        let all = get(move |State(st): State<CatalogState>, user: AuthUser, RawQuery(raw): RawQuery| async move {
            read::list(&st, &user, raw.as_deref(), level).await
        })
        .post(
            move |State(st): State<CatalogState>, user: AuthUser, headers: HeaderMap, body: Bytes| async move {
                write::create(&st, &user, &headers, &body, level).await
            },
        );
        let one = get(move |State(st): State<CatalogState>, user: AuthUser, Path(id): Path<String>| async move {
            read::one(&st, &user, &id, level).await
        })
        .patch(
            move |State(st): State<CatalogState>,
                  user: AuthUser,
                  Path(id): Path<String>,
                  headers: HeaderMap,
                  body: Bytes| async move { write::edit(&st, &user, &id, &headers, &body, level).await },
        )
        .delete(move |State(st): State<CatalogState>, user: AuthUser, Path(id): Path<String>| async move {
            write::remove(&st, &user, &id, level).await
        });
        router =
            router.route(&format!("{L}/{}/", level.path()), all).route(&format!("{L}/{}/{{id}}/", level.path()), one);
    }
    router
}

#[cfg(test)]
mod tests {
    use super::Level;

    #[test]
    fn sql_follows_the_tree() {
        let district = Level::District.sql();
        assert!(district.from.contains("JOIN `zone` z ON z.id = d.zone_id"));
        assert!(district.from.contains("JOIN `state` s ON s.id = z.state_id"));
        assert!(district.from.contains("JOIN `country` c ON c.id = s.country_id"));
        assert!(district.select.contains("c.name AS country, s.name AS state, z.name AS zone"));
        assert_eq!(district.searched, ["d.name", "z.name", "s.name", "cu.full_name", "uu.full_name"]);
        assert_eq!(district.uses.matches('?').count(), Level::District.references().len());
        let country = Level::Country.sql();
        assert!(!country.from.contains(" JOIN `state`"));
        assert!(country.lock.contains("CAST(NULL AS CHAR) AS parent"));
        assert_eq!(country.insert.matches('?').count(), 4);
        assert_eq!(Level::State.sql().insert.matches('?').count(), 5);
        assert_eq!(Level::Zone.sql().update.matches('?').count(), 4);
    }
}
