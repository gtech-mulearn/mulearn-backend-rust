//! Wave 4 muComics (`crates/comics`).
//!
//! Every test makes its own accounts ([`Cast`]) and rows (comics, genres,
//! chapters, pages, comments), written directly or through the routes, and
//! removes them at the end ([`Cast::finish`]): every muComics row of the
//! test's accounts first, then the accounts.

// Lane A: genres, comics, contributors, genre links.
mod comic_reads;
mod comic_writes;
mod contributors;
mod genres;
// Lane B: chapters, pages, uploads.
mod chapters;
mod pages;
mod uploads;
// Lane C: comments, moderation, reader.
mod comments;
mod moderation;
mod reader;

use axum::body::Body;
use axum::http::header;
use serde_json::Value;
use sqlx::MySqlPool;
use tokio::sync::{MutexGuard, RwLockReadGuard};

use crate::common::{Fixture, Pending, Res, TestApp, adding_accounts, drop_account, grant, request, throwaway, token};

/// The routes' prefix under `/api/v1/`.
pub const MC: &str = "muComics";

/// The role muComics moderation names.
pub const COMIC_ADMIN: &str = "Comic Admin";

/// Marks the [`COMIC_ADMIN`] role row these tests make.
const MADE_ROLE: &str = "muComics test role";

/// Makes the [`COMIC_ADMIN`] role, owned by the seeded owner of `Admins`
/// (a role [`grant`] makes is owned by the test's throwaway account and
/// goes with it, taking every other running test's links along).
/// [`Cast::finish`] removes it: the group tests need the test database to
/// hold no role of that title. A test that needs the role holds the group
/// tests' lock ([`crate::groups::serial`]) while it exists.
async fn comic_admin_role(pool: &MySqlPool) {
    sqlx::query(
        "INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at)
         SELECT UUID(), ?, ?, r.created_by, UTC_TIMESTAMP(), r.created_by, UTC_TIMESTAMP() FROM role r
         WHERE r.title = 'Admins' AND NOT EXISTS (SELECT 1 FROM role WHERE title = ?) LIMIT 1",
    )
    .bind(COMIC_ADMIN)
    .bind(MADE_ROLE)
    .bind(COMIC_ADMIN)
    .execute(pool)
    .await
    .unwrap();
}

/// Runs `sql` over `ids` ([`platform::sql::query_in`]), again after a
/// deadlock: parallel tests' cleanups lock neighbouring index ranges.
async fn delete_in(pool: &MySqlPool, sql: &str, ids: &[impl AsRef<str>]) {
    if ids.is_empty() {
        return;
    }
    for attempt in 1.. {
        match platform::sql::query_in(sql, &[], ids).execute(pool).await {
            Ok(_) => return,
            Err(e)
                if attempt < 5
                    && e.as_database_error().and_then(sqlx::error::DatabaseError::code).as_deref() == Some("40001") =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(50 * attempt)).await;
            }
            Err(e) => panic!("{sql}: {e}"),
        }
    }
}

/// The ids `sql` (one `{ids}` list) selects.
async fn ids_in(pool: &MySqlPool, sql: &str, ids: &[impl AsRef<str>]) -> Vec<String> {
    let rows: Vec<(String,)> = platform::sql::fetch_in(pool, sql, &[], ids).await.unwrap();
    rows.into_iter().map(|(id,)| id).collect()
}

/// A fresh mark: `w4c<8 hex>`.
pub fn mark() -> String {
    format!("w4c{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
}

/// A test's app and throwaway accounts.
pub struct Cast {
    pub t: TestApp,
    pub users: Vec<Fixture>,
    tokens: Vec<String>,
    _accounts: RwLockReadGuard<'static, ()>,
    /// Held while the [`COMIC_ADMIN`] role exists.
    role_lock: Option<MutexGuard<'static, ()>>,
}

/// One part of a multipart body: `(name, file name and type, bytes)`.
pub type Part<'a> = (&'a str, Option<(&'a str, &'a str)>, &'a [u8]);

impl Cast {
    /// The app (with `overrides`) and one account per entry of `roles`,
    /// given those verified role titles.
    pub async fn start(overrides: &[(&str, &str)], roles: &[&[&str]]) -> Option<Self> {
        // The accounts lock first, then the group tests' lock: the order the
        // group tests take them in.
        let accounts = adding_accounts().await;
        let needs_role = roles.iter().any(|titles| titles.contains(&COMIC_ADMIN));
        let role_lock = if needs_role { Some(crate::groups::serial().await) } else { None };
        let p = Pending::new(overrides).await?;
        if needs_role {
            comic_admin_role(&p.pool).await;
        }
        let mut users = Vec::new();
        for titles in roles {
            let user = throwaway(&p.pool, "w4c").await;
            for title in *titles {
                grant(&p.pool, &user, title, true, true).await;
            }
            users.push(user);
        }
        let tokens = users.iter().map(token).collect();
        Some(Self { t: p.start().await, users, tokens, _accounts: accounts, role_lock })
    }

    /// The `i`-th account's token, as the request helpers take it.
    pub fn tok(&self, who: Option<usize>) -> Option<&str> {
        who.map(|i| self.tokens[i].as_str())
    }

    /// The `i`-th account's id.
    pub fn id(&self, i: usize) -> &str {
        &self.users[i].id
    }

    /// The `i`-th account's muid.
    pub fn muid(&self, i: usize) -> &str {
        &self.users[i].muid
    }

    /// The pool.
    pub fn pool(&self) -> &MySqlPool {
        &self.t.pool
    }

    /// A JSON call to `muComics/<path>` as the `i`-th account (`None`: anonymous).
    pub async fn json(&self, method: &str, path: &str, who: Option<usize>, body: &Value) -> Res {
        self.t.json(method, &format!("{MC}/{path}"), self.tok(who), body).await
    }

    /// A GET of `muComics/<path>` as the `i`-th account (`None`: anonymous).
    pub async fn get(&self, path: &str, who: Option<usize>) -> Res {
        self.t.get(&format!("{MC}/{path}"), self.tok(who)).await
    }

    /// A call with a bodyless `method` (DELETE, POST) as the `i`-th account.
    pub async fn bare(&self, method: &str, path: &str, who: Option<usize>) -> Res {
        let req = request(method, &format!("{MC}/{path}"), self.tok(who)).body(Body::empty()).unwrap();
        self.t.call(req).await
    }

    /// A call with a refused token (P/opt routes answer 403/1000).
    pub async fn bad_token(&self, method: &str, path: &str) -> Res {
        let req = request(method, &format!("{MC}/{path}"), Some("not-a-token")).body(Body::empty()).unwrap();
        self.t.call(req).await
    }

    /// A multipart call with these parts as the `i`-th account.
    pub async fn parts(&self, method: &str, path: &str, who: Option<usize>, parts: &[Part<'_>]) -> Res {
        let boundary = "w4c-boundary";
        let mut body = Vec::new();
        for (name, file, data) in parts {
            body.extend(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"").bytes());
            if let Some((file_name, content_type)) = file {
                body.extend(format!("; filename=\"{file_name}\"\r\nContent-Type: {content_type}").bytes());
            }
            body.extend(b"\r\n\r\n");
            body.extend(*data);
            body.extend(b"\r\n");
        }
        body.extend(format!("--{boundary}--\r\n").bytes());
        let req = request(method, &format!("{MC}/{path}"), self.tok(who))
            .header(header::CONTENT_TYPE, format!("multipart/form-data; boundary={boundary}"))
            .body(Body::from(body))
            .unwrap();
        self.t.call(req).await
    }

    /// A comic created by the `creator`-th account in `status`, written
    /// directly: its id. Title `<mark> comic`, description `About it.`.
    pub async fn comic(&self, creator: usize, status: &str) -> String {
        self.comic_with(creator, status, &format!("{} comic", mark()), Some("About it.")).await
    }

    /// A comic with this title and description, written directly: its id.
    pub async fn comic_with(&self, creator: usize, status: &str, title: &str, description: Option<&str>) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO comic (id, title, slug, description, status, like_count, comment_count, bookmark_count,
             published_at, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, ?, ?, 0, 0, 0, IF(? = 'published', UTC_TIMESTAMP(), NULL), ?, UTC_TIMESTAMP(), ?,
             UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(title)
        .bind(format!("w4c-{id}"))
        .bind(description)
        .bind(status)
        .bind(status)
        .bind(self.id(creator))
        .bind(self.id(creator))
        .execute(self.pool())
        .await
        .unwrap();
        id
    }

    /// Links the `user`-th account to `comic` as `role`: the link id.
    pub async fn contributor(&self, comic: &str, user: usize, role: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO comic_contributor_link (id, comic_id, user_id, contributor_type, created_by, created_at)
             VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(comic)
        .bind(self.id(user))
        .bind(role)
        .bind(self.id(user))
        .execute(self.pool())
        .await
        .unwrap();
        id
    }

    /// A genre named `name` made by the `by`-th account: its id.
    pub async fn genre(&self, by: usize, name: &str, active: bool) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO genre (id, name, slug, is_active, updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(name)
        .bind(format!("w4c-{id}"))
        .bind(active)
        .bind(self.id(by))
        .bind(self.id(by))
        .execute(self.pool())
        .await
        .unwrap();
        id
    }

    /// A chapter of `comic` numbered `number` (`"1.00"`) in `status`, made
    /// by the `by`-th account: its id.
    pub async fn chapter(&self, comic: &str, by: usize, number: &str, status: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO chapter (id, comic_id, title, slug, description, chapter_number, status, published_at,
             updated_by, updated_at, created_by, created_at)
             VALUES (?, ?, ?, ?, 'Chapter text.', ?, ?, IF(? = 'published', UTC_TIMESTAMP(), NULL), ?,
             UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(comic)
        .bind(format!("Chapter {number}"))
        .bind(format!("w4c-{}", &id[..30]))
        .bind(number)
        .bind(status)
        .bind(status)
        .bind(self.id(by))
        .bind(self.id(by))
        .execute(self.pool())
        .await
        .unwrap();
        id
    }

    /// Page `number` of `chapter` showing `image_key`, made by the `by`-th
    /// account: its id.
    pub async fn page(&self, chapter: &str, by: usize, number: u32, image_key: &str) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO chapter_page (id, chapter_id, page_number, image_key, updated_by, updated_at, created_by,
             created_at) VALUES (?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(chapter)
        .bind(number)
        .bind(image_key)
        .bind(self.id(by))
        .bind(self.id(by))
        .execute(self.pool())
        .await
        .unwrap();
        id
    }

    /// A comment by the `user`-th account on `comic` (and `chapter`),
    /// replying to `parent`: its id. The comic's count is not changed.
    pub async fn comment(
        &self,
        comic: &str,
        chapter: Option<&str>,
        parent: Option<&str>,
        user: usize,
        message: &str,
    ) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO comic_comment (id, comic_id, chapter_id, parent_id, user_id, message, updated_by, updated_at,
             created_by, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, UTC_TIMESTAMP(), ?, UTC_TIMESTAMP())",
        )
        .bind(&id)
        .bind(comic)
        .bind(chapter)
        .bind(parent)
        .bind(self.id(user))
        .bind(message)
        .bind(self.id(user))
        .bind(self.id(user))
        .execute(self.pool())
        .await
        .unwrap();
        id
    }

    /// One column of one row, as text (`NULL` → `None`).
    pub async fn cell(&self, table: &str, column: &str, id: &str) -> Option<String> {
        let sql = format!("SELECT CAST({column} AS CHAR) FROM {table} WHERE id = ?");
        sqlx::query_scalar::<_, Option<String>>(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(self.pool()).await.unwrap()
    }

    /// Removes every muComics row of the test's accounts, then the accounts.
    /// Ids are read first without locks and rows deleted by id.
    pub async fn finish(self) {
        let pool = self.t.pool.clone();
        let ids: Vec<&str> = self.users.iter().map(|u| u.id.as_str()).collect();
        let mut comics = ids_in(&pool, "SELECT id FROM comic WHERE created_by IN ({ids})", &ids).await;
        for id in ids_in(&pool, "SELECT id FROM comic WHERE updated_by IN ({ids})", &ids).await {
            if !comics.contains(&id) {
                comics.push(id);
            }
        }
        let mut comments = ids_in(&pool, "SELECT id FROM comic_comment WHERE user_id IN ({ids})", &ids).await;
        comments.extend(ids_in(&pool, "SELECT id FROM comic_comment WHERE comic_id IN ({ids})", &comics).await);
        let chapters = ids_in(&pool, "SELECT id FROM chapter WHERE comic_id IN ({ids})", &comics).await;
        let genres = ids_in(&pool, "SELECT id FROM genre WHERE created_by IN ({ids})", &ids).await;
        delete_in(&pool, "DELETE FROM system_action_log WHERE entity_id IN ({ids})", &comments).await;
        delete_in(&pool, "DELETE FROM comic_comment WHERE parent_id IN ({ids})", &comments).await;
        delete_in(&pool, "DELETE FROM comic_comment WHERE id IN ({ids})", &comments).await;
        for sql in [
            "DELETE FROM comic_like_link WHERE comic_id IN ({ids})",
            "DELETE FROM comic_bookmark_link WHERE comic_id IN ({ids})",
            "DELETE FROM comic_reading_progress WHERE comic_id IN ({ids})",
        ] {
            delete_in(&pool, sql, &comics).await;
        }
        delete_in(&pool, "DELETE FROM chapter_page WHERE chapter_id IN ({ids})", &chapters).await;
        delete_in(&pool, "DELETE FROM chapter WHERE id IN ({ids})", &chapters).await;
        for sql in [
            "DELETE FROM comic_contributor_link WHERE comic_id IN ({ids})",
            "DELETE FROM comic_genre_link WHERE comic_id IN ({ids})",
            "DELETE FROM system_action_log WHERE entity_id IN ({ids})",
            "DELETE FROM comic WHERE id IN ({ids})",
        ] {
            delete_in(&pool, sql, &comics).await;
        }
        for sql in [
            "DELETE FROM comic_like_link WHERE user_id IN ({ids})",
            "DELETE FROM comic_bookmark_link WHERE user_id IN ({ids})",
            "DELETE FROM comic_reading_progress WHERE user_id IN ({ids})",
            "DELETE FROM comic_contributor_link WHERE user_id IN ({ids})",
        ] {
            delete_in(&pool, sql, &ids).await;
        }
        for sql in [
            "DELETE FROM system_action_log WHERE entity_id IN ({ids})",
            "DELETE FROM comic_genre_link WHERE genre_id IN ({ids})",
            "DELETE FROM genre WHERE id IN ({ids})",
        ] {
            delete_in(&pool, sql, &genres).await;
        }
        for user in &self.users {
            drop_account(&pool, user).await;
        }
        if self.role_lock.is_some() {
            sqlx::query("DELETE FROM role WHERE title = ? AND description = ?")
                .bind(COMIC_ADMIN)
                .bind(MADE_ROLE)
                .execute(&pool)
                .await
                .unwrap();
        }
    }
}

/// The audit rows about `id`: `(action, actor)`, oldest first.
pub async fn audits(pool: &MySqlPool, id: &str) -> Vec<(String, String)> {
    crate::media_content::audits(pool, id).await
}
