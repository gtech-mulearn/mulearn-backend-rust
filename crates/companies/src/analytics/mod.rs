//! Company analytics (Django analytics_views.py): the home summary, gig and
//! task figures, the talent pool and its insights, and the campus views.
//!
//! Every route is for any company actor (an inactive mentor gets nothing,
//! owner ruling Q1); without a company it answers Django's 404 text. Karma
//! counts approved logs only (W4-COM-14), and a query number that does not
//! parse is a 400 with `error_code` `INVALID_FILTER_VALUE` (W4-COM-7).

pub mod campus;
pub mod home;
pub mod pool;
pub mod trend;
pub mod work;

use platform::envelope::{ApiError, ApiResult};
use platform::pagination::query_last;
use platform::sql::{Arg, Where};
use serde_json::{Map, Value};
use sqlx::MySqlPool;

use crate::actor::Actor;
use crate::staff::{NOT_FOUND, acting, bad_number};
use crate::talent::directory::number;

/// The actor of an analytics route.
///
/// # Errors
/// Django's 404 text without a company; the inactive-mentor refusal.
pub async fn actor(pool: &MySqlPool, user_id: &str, raw: Option<&str>) -> ApiResult<Actor> {
    acting(pool, user_id, raw, ApiError::coded(404, NOT_FOUND)).await
}

/// Django's `"true"`, `"1"` or `"yes"`, any case.
///
/// ```
/// use companies::analytics::yes;
/// assert!(yes("TRUE") && yes("1") && yes("Yes"));
/// assert!(!yes("on") && !yes(""));
/// ```
pub fn yes(value: &str) -> bool {
    ["true", "1", "yes"].contains(&value.to_lowercase().as_str())
}

/// The talent pool of `raw` (`_public_learners_qs`), on `user u`: active,
/// public accounts without the Company role, narrowed by `karma_min`,
/// `karma_max`, `level_order_min`, `interested_in_work`,
/// `interested_in_gig_work`, `ig_ids` (comma-separated) and `district_id`.
///
/// # Errors
/// [`bad_number`] for a number that does not parse.
pub fn learners(raw: Option<&str>) -> Result<Where, ApiError> {
    let mut w = Where::default();
    w.and(platform::db::ACTIVE, []).and(crate::talent::PUBLIC, []).and(
        "NOT EXISTS (SELECT 1 FROM user_role_link rx JOIN role ro ON ro.id = rx.role_id
          WHERE rx.user_id = u.id AND ro.title = 'Company')",
        [],
    );
    let given = |key: &str| query_last(raw, key).filter(|v| !v.is_empty());
    let numbers = [
        ("karma_min", "EXISTS (SELECT 1 FROM wallet wx WHERE wx.user_id = u.id AND wx.karma >= ?)"),
        ("karma_max", "EXISTS (SELECT 1 FROM wallet wx WHERE wx.user_id = u.id AND wx.karma <= ?)"),
        (
            "level_order_min",
            "EXISTS (SELECT 1 FROM user_lvl_link lx JOIN level vx ON vx.id = lx.level_id
              WHERE lx.user_id = u.id AND vx.level_order >= ?)",
        ),
    ];
    for (key, term) in numbers {
        if let Some(v) = given(key) {
            w.and(term, [Arg::Int(number(&v).ok_or_else(bad_number)?)]);
        }
    }
    for key in ["interested_in_work", "interested_in_gig_work"] {
        if query_last(raw, key).is_some_and(|v| yes(&v)) {
            w.and(format!("u.{key} = 1"), []);
        }
    }
    if let Some(v) = given("ig_ids") {
        let ids: Vec<Arg> =
            v.split(',').map(platform::py::strip).filter(|s| !s.is_empty()).map(|s| Arg::Str(s.to_owned())).collect();
        if ids.is_empty() {
            w.and("FALSE", []);
        } else {
            let term = format!(
                "EXISTS (SELECT 1 FROM user_ig_link gx WHERE gx.user_id = u.id AND gx.ig_id IN ({}))",
                platform::sql::marks(ids.len())
            );
            w.and(term, ids);
        }
    }
    if let Some(v) = given("district_id") {
        w.and(
            "EXISTS (SELECT 1 FROM user_organization_link ox JOIN organization og ON og.id = ox.org_id
              WHERE ox.user_id = u.id AND og.district_id = ?)",
            [Arg::Str(v)],
        );
    }
    Ok(w)
}

/// A funnel: `Total`, then each of `keys` at 0, then the counts found (a
/// value outside `keys` is added after them, as Django's dict did).
///
/// ```
/// use companies::analytics::funnel;
/// let f = funnel(3, &["a", "b"], &[("b".into(), 2), ("x".into(), 1)]);
/// assert_eq!(serde_json::Value::Object(f).to_string(), r#"{"Total":3,"a":0,"b":2,"x":1}"#);
/// ```
pub fn funnel(total: i64, keys: &[&str], counts: &[(String, i64)]) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("Total".into(), Value::from(total));
    for k in keys {
        out.insert((*k).to_owned(), Value::from(0));
    }
    for (k, n) in counts {
        out.insert(k.clone(), Value::from(*n));
    }
    out
}

/// `f"{part / whole * 100:.2f}%"`, `"0.00%"` for an empty whole.
///
/// ```
/// use companies::analytics::rate;
/// assert_eq!(rate(1, 3), "33.33%");
/// assert_eq!(rate(5, 0), "0.00%");
/// ```
pub fn rate(part: i64, whole: i64) -> String {
    if whole > 0 { format!("{:.2}%", part as f64 / whole as f64 * 100.0) } else { "0.00%".into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_filters_bind_one_value_per_mark() {
        let raw = "karma_min=5&karma_max=9&level_order_min=2&interested_in_work=yes&interested_in_gig_work=no&ig_ids=a,%20b,&district_id=d";
        let w = learners(Some(raw)).unwrap();
        assert_eq!(w.sql().matches('?').count(), w.args().len());
        assert!(w.sql().contains("u.interested_in_work = 1"));
        assert!(!w.sql().contains("u.interested_in_gig_work = 1"));
        assert!(w.sql().contains("gx.ig_id IN (?, ?)"));
        assert_eq!(w.args().last(), Some(&Arg::Str("d".into())));
    }

    #[test]
    fn empty_ig_lists_match_nobody_and_bad_numbers_refuse() {
        assert!(learners(Some("ig_ids=,%20,")).unwrap().terms().contains(&"FALSE".to_owned()));
        assert!(learners(Some("karma_min=x")).is_err());
        assert!(learners(Some("level_order_min=1.0")).is_err());
        assert_eq!(learners(None).unwrap().args().len(), 0);
    }
}
