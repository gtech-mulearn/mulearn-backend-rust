//! A project as `ProjectSerializer` writes it (projects_serializer.py),
//! and the member, vote and comment shapes.
//!
//! Every child kind of a set of projects loads in one query (W4-PRJ-4:
//! Django ran one per vote and per comment); member pictures are looked up
//! in one blocking task. Logos and images are relative `/muback-media/…`
//! URLs, as Django's `ImageField` gives them without a request.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use platform::media::Picture;
use platform::sql::{IDS, fetch_in};
use platform::time::drf_datetime;
use serde::Serialize;
use sqlx::MySqlConnection;

use super::files::media_url;
use crate::ProjectsState;

/// The project columns a page or a detail selects (`p` and its two users).
pub const SELECT: &str = "SELECT p.id, p.title, p.description, p.status, p.logo, p.created_by AS created_by_id,
        cu.full_name AS created_by, cu.muid AS created_by_muid, uu.full_name AS updated_by,
        p.created_at, p.updated_at
   FROM projects p LEFT JOIN `user` cu ON cu.id = p.created_by LEFT JOIN `user` uu ON uu.id = p.updated_by";

/// One row of [`SELECT`].
#[derive(Debug, sqlx::FromRow)]
pub struct Row {
    id: String,
    title: String,
    description: String,
    status: String,
    logo: Option<String>,
    created_by_id: String,
    created_by: Option<String>,
    created_by_muid: Option<String>,
    updated_by: Option<String>,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

/// `{image}`.
#[derive(Debug, Serialize)]
struct Image {
    image: Option<String>,
}

/// `ProjectLinkSerializer`.
#[derive(Debug, Serialize, sqlx::FromRow)]
struct Link {
    #[serde(skip)]
    project_id: String,
    id: String,
    label: String,
    url: String,
    position: i32,
}

/// `ProjectSkillSerializer`.
#[derive(Debug, Serialize, sqlx::FromRow)]
struct Skill {
    #[serde(skip)]
    project_id: String,
    id: String,
    name: Option<String>,
    code: Option<String>,
    icon: Option<String>,
}

/// `ProjectMemberSerializer`.
#[derive(Debug, Serialize)]
pub struct Member {
    id: String,
    is_linked: bool,
    user_id: Option<String>,
    muid: Option<String>,
    full_name: Option<String>,
    profile_pic: Option<String>,
    external_name: Option<String>,
    role: Option<String>,
    created_at: String,
}

/// `VoteSerializer` and `CommentSerializer`: `{id, <kind>, project, user,
/// user_id, created_at, updated_at}`.
#[derive(Debug, Serialize)]
pub struct Note {
    id: String,
    #[serde(flatten)]
    body: NoteBody,
    project: String,
    user: Option<String>,
    user_id: String,
    created_at: String,
    updated_at: String,
}

/// The one field a vote and a comment differ in.
#[derive(Debug, Serialize)]
enum NoteBody {
    #[serde(rename = "vote")]
    Vote(String),
    #[serde(rename = "comment")]
    Comment(String),
}

/// `ProjectSerializer`.
#[derive(Debug, Serialize)]
pub struct Project {
    id: String,
    title: String,
    description: String,
    status: String,
    logo: Option<String>,
    images: Vec<Image>,
    links: Vec<Link>,
    skills: Vec<Skill>,
    members: Vec<Member>,
    votes: Vec<Note>,
    comments: Vec<Note>,
    created_by: Option<String>,
    created_by_id: String,
    created_by_muid: Option<String>,
    updated_by: Option<String>,
    created_at: String,
    updated_at: String,
}

/// A member row with its user's columns.
#[derive(Debug, sqlx::FromRow)]
pub struct MemberRow {
    id: String,
    project_id: String,
    user_id: Option<String>,
    muid: Option<String>,
    full_name: Option<String>,
    external_name: Option<String>,
    role: Option<String>,
    created_at: NaiveDateTime,
}

/// The member columns; filter with `WHERE`.
pub const MEMBERS: &str =
    "SELECT m.id, m.project_id, m.user_id, u.muid, u.full_name, m.external_name, m.role, m.created_at
   FROM project_members m LEFT JOIN `user` u ON u.id = m.user_id";

/// A vote or comment row with its author's name.
#[derive(Debug, sqlx::FromRow)]
pub struct NoteRow {
    id: String,
    body: String,
    project_id: String,
    full_name: Option<String>,
    user_id: String,
    created_at: NaiveDateTime,
    updated_at: NaiveDateTime,
}

/// Vote columns as a [`NoteRow`]; filter with `WHERE`.
pub const VOTES: &str = "SELECT v.id, v.vote AS body, v.project_id, u.full_name, v.user_id, v.created_at, v.updated_at
   FROM projects_votes v LEFT JOIN `user` u ON u.id = v.user_id";

/// Comment columns as a [`NoteRow`]; filter with `WHERE`.
pub const COMMENTS: &str =
    "SELECT c.id, c.comment AS body, c.project_id, u.full_name, c.user_id, c.created_at, c.updated_at
   FROM projects_comments c LEFT JOIN `user` u ON u.id = c.user_id";

impl NoteRow {
    /// As `VoteSerializer` writes it.
    pub fn vote(self) -> Note {
        let body = NoteBody::Vote(self.body.clone());
        self.note(body)
    }

    /// As `CommentSerializer` writes it.
    pub fn comment(self) -> Note {
        let body = NoteBody::Comment(self.body.clone());
        self.note(body)
    }

    fn note(self, body: NoteBody) -> Note {
        Note {
            id: self.id,
            body,
            project: self.project_id,
            user: self.full_name,
            user_id: self.user_id,
            created_at: drf_datetime(self.created_at),
            updated_at: drf_datetime(self.updated_at),
        }
    }
}

/// Members as `ProjectMemberSerializer` writes them, with the pictures of
/// linked users looked up in one task.
pub async fn members(st: &ProjectsState, rows: Vec<MemberRow>) -> Vec<(String, Member)> {
    let linked: Vec<String> = rows.iter().filter_map(|r| r.user_id.clone()).collect();
    let mut pictures = st.core.media.urls(Picture::Profile, linked).await.into_iter();
    rows.into_iter()
        .map(|r| {
            let profile_pic = if r.user_id.is_some() { pictures.next().flatten() } else { None };
            let full_name = if r.user_id.is_some() { r.full_name } else { r.external_name.clone() };
            let member = Member {
                id: r.id,
                is_linked: r.user_id.is_some(),
                muid: r.user_id.as_ref().and(r.muid),
                user_id: r.user_id,
                full_name,
                profile_pic,
                external_name: r.external_name,
                role: r.role,
                created_at: drf_datetime(r.created_at),
            };
            (r.project_id, member)
        })
        .collect()
}

/// Groups `items` by project id, each project's in order.
fn by_project<T>(items: impl IntoIterator<Item = (String, T)>) -> HashMap<String, Vec<T>> {
    let mut out: HashMap<String, Vec<T>> = HashMap::new();
    for (project, item) in items {
        out.entry(project).or_default().push(item);
    }
    out
}

/// The projects of `rows`, in order, with every child: seven queries and
/// one picture lookup whatever the number of rows.
///
/// # Errors
/// A database error.
pub async fn projects(st: &ProjectsState, conn: &mut MySqlConnection, rows: Vec<Row>) -> sqlx::Result<Vec<Project>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let images: Vec<(String, Option<String>)> = fetch_in(
        &mut *conn,
        &format!("SELECT project_id, image FROM project_images WHERE project_id IN ({IDS}) ORDER BY created_at, id"),
        &[],
        &ids,
    )
    .await?;
    let links: Vec<Link> = fetch_in(
        &mut *conn,
        &format!(
            "SELECT project_id, id, label, url, position FROM project_links WHERE project_id IN ({IDS})
              ORDER BY position, created_at, id"
        ),
        &[],
        &ids,
    )
    .await?;
    let skills: Vec<Skill> = fetch_in(
        &mut *conn,
        &format!(
            "SELECT l.project_id, s.id, s.name, s.code, s.icon FROM project_skill_link l JOIN skill s ON s.id = l.skill_id
              WHERE l.project_id IN ({IDS}) ORDER BY l.created_at, l.id"
        ),
        &[],
        &ids,
    )
    .await?;
    let member_rows: Vec<MemberRow> = fetch_in(
        &mut *conn,
        &format!("{MEMBERS} WHERE m.project_id IN ({IDS}) ORDER BY m.created_at, m.id"),
        &[],
        &ids,
    )
    .await?;
    let votes: Vec<NoteRow> =
        fetch_in(&mut *conn, &format!("{VOTES} WHERE v.project_id IN ({IDS}) ORDER BY v.created_at, v.id"), &[], &ids)
            .await?;
    let comments: Vec<NoteRow> = fetch_in(
        &mut *conn,
        &format!("{COMMENTS} WHERE c.project_id IN ({IDS}) ORDER BY c.created_at, c.id"),
        &[],
        &ids,
    )
    .await?;
    let mut images =
        by_project(images.into_iter().map(|(p, i)| (p, Image { image: i.as_deref().and_then(media_url) })));
    let mut links = by_project(links.into_iter().map(|l| (l.project_id.clone(), l)));
    let mut skills = by_project(skills.into_iter().map(|s| (s.project_id.clone(), s)));
    let mut members = by_project(members(st, member_rows).await);
    let mut votes = by_project(votes.into_iter().map(|v| (v.project_id.clone(), v.vote())));
    let mut comments = by_project(comments.into_iter().map(|c| (c.project_id.clone(), c.comment())));
    Ok(rows
        .into_iter()
        .map(|r| Project {
            images: images.remove(&r.id).unwrap_or_default(),
            links: links.remove(&r.id).unwrap_or_default(),
            skills: skills.remove(&r.id).unwrap_or_default(),
            members: members.remove(&r.id).unwrap_or_default(),
            votes: votes.remove(&r.id).unwrap_or_default(),
            comments: comments.remove(&r.id).unwrap_or_default(),
            logo: r.logo.as_deref().and_then(media_url),
            id: r.id,
            title: r.title,
            description: r.description,
            status: r.status,
            created_by: r.created_by,
            created_by_id: r.created_by_id,
            created_by_muid: r.created_by_muid,
            updated_by: r.updated_by,
            created_at: drf_datetime(r.created_at),
            updated_at: drf_datetime(r.updated_at),
        })
        .collect())
}

/// One project as `{"Project": P}` would hold it, `None` when the row is
/// gone.
///
/// # Errors
/// A database error.
pub async fn one(st: &ProjectsState, conn: &mut MySqlConnection, id: &str) -> sqlx::Result<Option<Project>> {
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE p.id = ?")))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(row) = row else { return Ok(None) };
    Ok(projects(st, conn, vec![row]).await?.pop())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at() -> NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_opt(3, 4, 5).unwrap()
    }

    fn note(body: &str) -> NoteRow {
        NoteRow {
            id: "n1".into(),
            body: body.into(),
            project_id: "p1".into(),
            full_name: Some("Ann".into()),
            user_id: "u1".into(),
            created_at: at(),
            updated_at: at(),
        }
    }

    #[test]
    fn votes_and_comments_keep_django_keys_in_order() {
        let vote = serde_json::to_value(note("upvote").vote()).unwrap();
        let keys: Vec<&String> = vote.as_object().unwrap().keys().collect();
        assert_eq!(keys, ["id", "vote", "project", "user", "user_id", "created_at", "updated_at"]);
        assert_eq!(vote["vote"], "upvote");
        let comment = serde_json::to_value(note("hi").comment()).unwrap();
        assert_eq!(
            comment,
            json!({"id": "n1", "comment": "hi", "project": "p1", "user": "Ann", "user_id": "u1",
                   "created_at": "2026-01-02T03:04:05Z", "updated_at": "2026-01-02T03:04:05Z"})
        );
    }

    #[test]
    fn children_group_by_project_in_order() {
        let grouped = by_project([("a".to_owned(), 1), ("b".to_owned(), 2), ("a".to_owned(), 3)]);
        assert_eq!(grouped["a"], [1, 3]);
        assert_eq!(grouped["b"], [2]);
    }
}
