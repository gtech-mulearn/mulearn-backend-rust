//! `GET <org_id>/` and `GET <org_id>/karma-by-cluster/`: Django's `CampusDetailsPublicAPI` with
//! `CampusDetailsPublicSerializer`, and `CampusKarmaByClusterAPI`, for any logged-in caller and any College
//! (400 "College not found" / "Campus not found" otherwise).
//!
//! `{org_id, college_name, campus_code[, campus_zone], total_karma, total_members, active_members, rank,
//! social_links, campus_lead, execom, top_10_campus_leaderboard, active_ig_chapters, karma_by_cluster}`,
//! names, karma and pictures only (owner default B-Q3), its sections read at the same time and every
//! picture looked up in one batch:
//! - the figures count members, "active" being an approved karma log in the last 30 days (W3-CMP-10);
//! - `campus_lead` is the first held Campus Lead link of a member by link id, and `execom` every held
//!   execom link (Django also showed pending requests: W3-CMP-8);
//! - the top ten, the chapters and the clusters are [`super::sections`]'.

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::response::Response;
use chrono::Utc;
use platform::auth::AuthUser;
use platform::envelope::{self, ApiResult};
use platform::media::Picture;
use serde_json::{Value, json};
use site::campus::parts::{execom_ig, social_links};

use super::campus::{self, Campus, Figures, Office, Windows};
use super::sections::{self, Learner};
use super::{NO_CAMPUS, NO_COLLEGE, active_since, college_named, not_linked};
use crate::CampusState;

/// Profile pictures by user id.
pub type Pictures = HashMap<String, Option<String>>;

/// The page's sections other than its figures.
#[derive(Debug, Clone, PartialEq)]
pub struct Sections {
    /// The college's links.
    pub social: Vec<Value>,
    /// Its members' held offices.
    pub offices: Vec<Office>,
    /// Its top members.
    pub top: Vec<Learner>,
    /// Its active IG chapters.
    pub chapters: Vec<Value>,
    /// Karma by category.
    pub clusters: Value,
}

impl Sections {
    /// The Campus Lead shown: the first lead link.
    pub fn lead(&self) -> Option<&Office> {
        self.offices.iter().find(|o| o.is_lead)
    }

    /// The execom links.
    pub fn execom(&self) -> impl Iterator<Item = &Office> {
        self.offices.iter().filter(|o| o.is_execom)
    }

    /// Everyone whose picture the page shows.
    pub fn people(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.top.iter().map(|l| l.user_id.clone()).collect();
        ids.extend(self.lead().into_iter().chain(self.execom()).map(|o| o.user_id.clone()));
        ids.sort_unstable();
        ids.dedup();
        ids
    }
}

/// The answer, in Django's keys and order.
pub fn body(c: &Campus, f: &Figures, s: &Sections, pics: &Pictures) -> Value {
    let pic = |user: &str| pics.get(user).cloned().flatten();
    let lead = s.lead().map(|o| {
        json!({ "user_id": o.user_id, "full_name": o.full_name, "muid": o.muid, "profile_pic": pic(&o.user_id), "role": o.title })
    });
    let execom: Vec<Value> = s
        .execom()
        .map(|o| {
            json!({
                "id": o.id, "user_id": o.user_id, "full_name": o.full_name, "muid": o.muid,
                "profile_pic": pic(&o.user_id), "role_title": o.title, "ig_name": execom_ig(&o.title),
            })
        })
        .collect();
    let top: Vec<Value> = s
        .top
        .iter()
        .zip(1..)
        .map(|(l, rank): (&Learner, i64)| {
            json!({
                "rank": rank, "user_id": l.user_id, "full_name": l.full_name, "muid": l.muid,
                "profile_pic": pic(&l.user_id), "karma": l.karma,
            })
        })
        .collect();
    let mut m = c.head();
    for (k, v) in [
        ("total_karma", json!(f.karma)),
        ("total_members", json!(f.members)),
        ("active_members", json!(f.active)),
        ("rank", json!(c.rank())),
        ("social_links", json!(s.social)),
        ("campus_lead", json!(lead)),
        ("execom", json!(execom)),
        ("top_10_campus_leaderboard", json!(top)),
        ("active_ig_chapters", json!(s.chapters)),
        ("karma_by_cluster", s.clusters.clone()),
    ] {
        m.insert(k.into(), v);
    }
    Value::Object(m)
}

/// `GET <org_id>/`.
pub async fn read(State(st): State<CampusState>, _user: AuthUser, Path(org_id): Path<String>) -> ApiResult<Response> {
    let college = college_named(&st, &org_id, NO_COLLEGE).await?;
    let now = Utc::now().naive_utc();
    let from = active_since(now);
    let pool = &st.core.pool;
    let (row, figures, social, offices, top, chapters, clusters) = tokio::try_join!(
        Campus::load(pool, &college),
        campus::figures(pool, &college, Windows { from, before: from, recent: from }),
        social_links(pool, &college),
        campus::offices(pool, &college),
        sections::top(pool, &college),
        sections::chapters(pool, &college),
        sections::clusters(pool, &college),
    )?;
    let row = row.ok_or_else(not_linked)?;
    let s = Sections { social, offices, top, chapters, clusters };
    let people = s.people();
    let urls = st.core.media.urls(Picture::Profile, people.clone()).await;
    let pics: Pictures = people.into_iter().zip(urls).collect();
    Ok(envelope::ok(&body(&row, &figures, &s, &pics)))
}

/// `GET <org_id>/karma-by-cluster/`.
pub async fn clusters(
    State(st): State<CampusState>,
    _user: AuthUser,
    Path(org_id): Path<String>,
) -> ApiResult<Response> {
    let college = college_named(&st, &org_id, NO_CAMPUS).await?;
    Ok(envelope::ok(&sections::clusters(&st.core.pool, &college).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn office(id: &str, is_lead: bool, is_execom: bool) -> Office {
        Office {
            id: format!("rl-{id}"),
            user_id: id.into(),
            full_name: id.to_uppercase(),
            muid: format!("{id}@mulearn"),
            title: if is_lead { "Campus Lead".into() } else { "WEB CampusIGLead".into() },
            is_lead,
            is_enabler: false,
            is_execom,
        }
    }

    fn sections() -> Sections {
        Sections {
            social: vec![],
            offices: vec![office("b", false, true), office("a", true, true), office("c", true, false)],
            top: vec![Learner { user_id: "a".into(), full_name: "A".into(), muid: "a@mulearn".into(), karma: 9 }],
            chapters: vec![],
            clusters: json!({}),
        }
    }

    #[test]
    fn the_first_lead_link_is_the_lead_and_pictures_are_asked_once() {
        let s = sections();
        assert_eq!(s.lead().map(|o| o.user_id.as_str()), Some("a"));
        assert_eq!(s.execom().map(|o| o.user_id.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        assert_eq!(s.people(), ["a", "b"]);
    }

    #[test]
    fn the_body_keeps_djangos_order_and_shapes() {
        let c = Campus {
            id: "c".into(),
            title: "T".into(),
            code: "C".into(),
            zone: Some("Z".into()),
            zoned: true,
            cached_members: 0,
            ahead: 0,
        };
        let f = Figures { members: 3, karma: 9, active: 1, active_before: 0, earned: 0, earned_recent: 0 };
        let pics = Pictures::from([("a".to_owned(), Some("https://x/a.png".to_owned()))]);
        let got = body(&c, &f, &sections(), &pics);
        let keys: Vec<&str> = got.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "org_id",
                "college_name",
                "campus_code",
                "campus_zone",
                "total_karma",
                "total_members",
                "active_members",
                "rank",
                "social_links",
                "campus_lead",
                "execom",
                "top_10_campus_leaderboard",
                "active_ig_chapters",
                "karma_by_cluster"
            ]
        );
        assert_eq!(
            got["campus_lead"].to_string(),
            r#"{"user_id":"a","full_name":"A","muid":"a@mulearn","profile_pic":"https://x/a.png","role":"Campus Lead"}"#
        );
        assert_eq!(got["execom"][0]["ig_name"], "WEB");
        assert_eq!(got["execom"][0]["profile_pic"], Value::Null);
        assert_eq!(
            got["top_10_campus_leaderboard"].to_string(),
            r#"[{"rank":1,"user_id":"a","full_name":"A","muid":"a@mulearn","profile_pic":"https://x/a.png","karma":9}]"#
        );
        assert_eq!(got["rank"], Value::Null);
    }
}
