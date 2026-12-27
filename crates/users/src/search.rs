//! `GET search/`: the user directory behind every person picker (public,
//! as the owner ruled: Q4, W2-USR-23).
//!
//! Filters `role` (a verified link of that title), `ig_id` and `org_id`
//! match through `EXISTS`, so a user with two matching links is listed once;
//! Django's joins listed them twice. The order is karma, highest first, then
//! the id (W2-USR-17: equal karma had no order, so users moved between
//! pages). Anonymous callers get 60 searches a minute per client: Django had
//! no limit, and every call scans every user.

use axum::extract::{RawQuery, State};
use axum::response::Response;
use platform::ApiResult;
use platform::auth::MaybeUser;
use platform::client_ip::ClientIp;
use platform::media::Picture;
use platform::paged::{List, respond};
use platform::pagination::{PageQuery, SortMap, query_last};
use platform::sql::{Arg, Where, fetch_in};
use platform::throttle::{Limiter, Rate};
use serde_json::{Value, json};
use std::collections::HashMap;

use crate::UsersState;

/// Anonymous searches allowed per client and minute.
pub const ANONYMOUS_RATE: Rate = Rate::per_minute(60);

/// The anonymous-search limiter at `factor` times [`ANONYMOUS_RATE`].
pub fn limiter(factor: u32) -> Limiter {
    Limiter::new("user_search", ANONYMOUS_RATE.times(factor))
}

const USERS: List<'static> = List {
    count_from: "FROM `user` u",
    select: "SELECT u.id, u.full_name, u.muid, w.karma FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id",
    sort: SortMap(&[]),
    tiebreak: "u.id",
    default_order: "w.karma DESC, u.id",
};

/// The searched columns.
pub const SEARCHED: &[&str] = &["u.full_name", "u.muid"];

/// The filter of a query string: active users, then each filter sent.
pub fn filter(raw: Option<&str>) -> Where {
    let mut w = Where::default();
    w.and(platform::db::ACTIVE, []);
    let sent = |key| query_last(raw, key).filter(|v| !v.is_empty());
    if let Some(role) = sent("role") {
        w.and(
            concat!(
                "EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                      WHERE rl.user_id = u.id AND rl.verified = 1 AND r.title = ? AND ",
                platform::link_in_force!("rl"),
                ")"
            ),
            [Arg::Str(role)],
        );
    }
    if let Some(ig) = sent("ig_id") {
        w.and("EXISTS (SELECT 1 FROM user_ig_link il WHERE il.user_id = u.id AND il.ig_id = ?)", [Arg::Str(ig)]);
    }
    if let Some(org) = sent("org_id") {
        w.and(
            "EXISTS (SELECT 1 FROM user_organization_link ol WHERE ol.user_id = u.id AND ol.org_id = ?)",
            [Arg::Str(org)],
        );
    }
    w.search(SEARCHED, PageQuery::parse(raw).search.as_deref());
    w
}

/// Groups `(user_id, item)` rows by user, keeping row order.
pub fn by_user(rows: Vec<(String, Value)>) -> HashMap<String, Vec<Value>> {
    let mut out: HashMap<String, Vec<Value>> = HashMap::new();
    for (user, item) in rows {
        out.entry(user).or_default().push(item);
    }
    out
}

/// `GET search/`.
pub async fn search(
    State(st): State<UsersState>,
    MaybeUser(caller): MaybeUser,
    ClientIp(ip): ClientIp,
    RawQuery(raw): RawQuery,
) -> ApiResult<Response> {
    if caller.is_none() {
        st.search.check(&ip.to_string())?;
    }
    let raw = raw.as_deref();
    let w = filter(raw);
    let page = USERS.fetch::<(String, String, String, Option<i64>)>(&st.core.pool, raw, &w.sql(), w.args()).await?;
    let ids: Vec<String> = page.rows.iter().map(|r| r.0.clone()).collect();
    let pool = &st.core.pool;
    let igs: Vec<(String, String, String)> = fetch_in(
        pool,
        "SELECT l.user_id, g.id, g.name FROM user_ig_link l JOIN interest_group g ON g.id = l.ig_id
          WHERE l.user_id IN ({ids}) ORDER BY l.id",
        &[],
        &ids,
    )
    .await?;
    let orgs: Vec<(String, String, String, Option<String>, String)> = fetch_in(
        pool,
        "SELECT l.user_id, o.id, o.title, o.code, o.org_type FROM user_organization_link l
           JOIN organization o ON o.id = l.org_id WHERE l.user_id IN ({ids}) ORDER BY l.id",
        &[],
        &ids,
    )
    .await?;
    let mut igs = by_user(igs.into_iter().map(|(u, id, name)| (u, json!({"id": id, "name": name}))).collect());
    let mut orgs = by_user(
        orgs.into_iter()
            .map(|(u, id, title, code, kind)| (u, json!({"id": id, "title": title, "code": code, "org_type": kind})))
            .collect(),
    );
    let pictures = st.core.media.urls(Picture::Profile, ids).await;
    let data: Vec<Value> = page
        .rows
        .into_iter()
        .zip(pictures)
        .map(|((id, full_name, muid, karma), picture)| {
            json!({
                "id": id,
                "full_name": full_name,
                "muid": muid,
                "interest_groups": igs.remove(&id).unwrap_or_default(),
                "organizations": orgs.remove(&id).unwrap_or_default(),
                "profile_pic": picture,
                "karma": karma.map(|k| k.to_string()),
            })
        })
        .collect();
    Ok(respond(&data, &page.pagination))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anonymous_callers_get_sixty_a_minute_each() {
        let l = limiter(1);
        for _ in 0..60 {
            assert!(l.take("1.2.3.4").is_ok());
        }
        assert!(l.take("1.2.3.4").is_err());
        assert!(l.take("5.6.7.8").is_ok(), "per client");
        let wide = limiter(10);
        for _ in 0..600 {
            assert!(wide.take("1.2.3.4").is_ok());
        }
    }

    #[test]
    fn filters_are_bound_and_only_when_sent() {
        let w = filter(Some("role=Mentor&ig_id=&org_id=o1&search=ab"));
        assert_eq!(w.args().len(), 4, "role, org and the two searched columns: {:?}", w.args());
        assert!(!w.sql().contains("il.ig_id"), "an empty ig_id is not a filter");
        assert_eq!(filter(None).args().len(), 0);
    }

    #[test]
    fn rows_group_by_user_in_order() {
        let g = by_user(vec![("a".into(), json!(1)), ("b".into(), json!(2)), ("a".into(), json!(3))]);
        assert_eq!(g["a"], [json!(1), json!(3)]);
        assert_eq!(g["b"], [json!(2)]);
    }
}
