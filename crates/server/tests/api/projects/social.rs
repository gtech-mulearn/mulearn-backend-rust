//! Votes and comments: only on published projects the caller may see, no
//! self-votes (W4-PRJ-6, W4-PRJ-11); comments are capped, cannot move, and
//! the project's owner or an Admin may remove them (W4-PRJ-5).

use platform::time::drf_datetime;
use serde_json::json;

use super::{P, People, mark, member, project};
use crate::common::{TestApp, adding_accounts, admin, token};

/// `(created_at, updated_at)` of a vote or comment row.
async fn stamps(pool: &sqlx::MySqlPool, table: &str, id: &str) -> (String, String) {
    let sql = format!("SELECT created_at, updated_at FROM {table} WHERE id = ?");
    let (c, u): (chrono::NaiveDateTime, chrono::NaiveDateTime) =
        sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(id).fetch_one(pool).await.unwrap();
    (drf_datetime(c), drf_datetime(u))
}

#[tokio::test]
async fn votes_go_to_other_peoples_published_projects() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "prjvote", 3).await;
    let (owner, mate, voter) = (&p.users[0], &p.users[1], &p.users[2]);
    let live = project(&t.pool, owner, "published", &mark("v1")).await;
    let draft = project(&t.pool, owner, "draft", &mark("v2")).await;
    member(&t.pool, &draft, mate).await;
    let vote = |project: &str, value: &str| json!({"project": project, "vote": value});
    let path = format!("{P}/vote/");
    t.json("POST", &path, Some(p.tok(0)), &vote(&live, "upvote"))
        .await
        .assert_bad("you cannot vote on your own project");
    t.json("POST", &path, Some(p.tok(2)), &vote(&draft, "upvote")).await.assert_bad("project not found");
    t.json("POST", &path, Some(p.tok(1)), &vote(&draft, "upvote"))
        .await
        .assert_bad("only published projects take votes and comments");
    t.json("POST", &path, Some(p.tok(2)), &vote(&live, "Upvote")).await.assert_bad("invalid vote value");
    t.json("POST", &path, Some(p.tok(2)), &vote("nope", "upvote")).await.assert_bad("project not found");
    let first = t.json("POST", &path, Some(p.tok(2)), &vote(&live, "upvote")).await.ok()["Vote"].clone();
    let again = t.json("POST", &path, Some(p.tok(2)), &vote(&live, "downvote")).await.ok()["Vote"].clone();
    let id = again["id"].as_str().unwrap().to_owned();
    assert_eq!(first["id"], again["id"], "one vote per person, changed in place");
    let (created, updated) = stamps(&t.pool, "projects_votes", &id).await;
    assert_eq!(
        again,
        json!({"id": id, "vote": "downvote", "project": live, "user": "Throwaway", "user_id": voter.id,
               "created_at": created, "updated_at": updated})
    );
    let shown = t.get(&format!("{P}/{live}/"), Some(p.tok(1))).await.ok()["Project"]["votes"].clone();
    assert_eq!(shown, json!([again]));
    let listed = t.get(&format!("{P}/?created_by={}&sortBy=-upvotes", owner.id), Some(p.tok(1))).await;
    assert_eq!(listed.ok()["pagination"]["count"], 1);
    t.json("DELETE", &format!("{P}/vote/{id}/"), Some(p.tok(1)), &json!({})).await.assert_bad("vote not found");
    let res = t.json("DELETE", &format!("{P}/vote/{id}/"), Some(p.tok(2)), &json!({})).await;
    assert_eq!(res.general(), Some("Vote deleted successfully"));
    p.drop(&t.pool).await;
}

#[tokio::test]
async fn comments_are_capped_stay_put_and_the_owner_or_an_admin_may_remove_them() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let p = People::new(&t.pool, "prjcom", 3).await;
    let (owner, writer) = (&p.users[0], &p.users[2]);
    let live = project(&t.pool, owner, "published", &mark("c1")).await;
    let other = project(&t.pool, owner, "published", &mark("c2")).await;
    let draft = project(&t.pool, owner, "draft", &mark("c3")).await;
    let path = format!("{P}/comment/");
    let res = t.json("POST", &path, Some(p.tok(2)), &json!({"comment": "x".repeat(2001), "project": live})).await;
    assert_eq!(
        res.json["message"]["general"][0],
        json!({"comment": ["Ensure this field has no more than 2000 characters."]})
    );
    let res = t.json("POST", &path, Some(p.tok(2)), &json!({"comment": "hi", "project": draft})).await;
    assert_eq!(
        res.json["message"]["general"][0],
        json!({"project": [format!("Invalid pk \"{draft}\" - object does not exist.")]})
    );
    t.json("POST", &path, Some(p.tok(0)), &json!({"comment": "hi", "project": draft}))
        .await
        .assert_bad("only published projects take votes and comments");
    let res = t.json("POST", &path, Some(p.tok(2)), &json!({"comment": " Nice "})).await;
    assert_eq!(res.json["message"]["general"][0], json!({"project": ["This field may not be null."]}));
    let made =
        t.json("POST", &path, Some(p.tok(2)), &json!({"comment": " Nice ", "project": live})).await.ok()["Comment"]
            .clone();
    let id = made["id"].as_str().unwrap().to_owned();
    let (created, updated) = stamps(&t.pool, "projects_comments", &id).await;
    assert_eq!(
        made,
        json!({"id": id, "comment": "Nice", "project": live, "user": "Throwaway", "user_id": writer.id,
               "created_at": created, "updated_at": updated})
    );
    let one = format!("{P}/comment/{id}/");
    t.json("PUT", &one, Some(p.tok(1)), &json!({"comment": "mine now"}))
        .await
        .assert_bad("comment not found or not owned");
    let edited =
        t.json("PUT", &one, Some(p.tok(2)), &json!({"comment": "Better", "project": other})).await.ok()["Comment"]
            .clone();
    assert_eq!(
        (edited["comment"].clone(), edited["project"].clone()),
        (json!("Better"), json!(live)),
        "the project is read-only"
    );
    t.json("DELETE", &one, Some(p.tok(1)), &json!({})).await.assert_bad("comment not found or not owned");
    let res = t.json("DELETE", &one, Some(p.tok(0)), &json!({})).await;
    assert_eq!(res.general(), Some("comment deleted successfully"), "the project's owner moderates");
    let again =
        t.json("POST", &path, Some(p.tok(2)), &json!({"comment": "Back", "project": live})).await.ok()["Comment"]["id"]
            .clone();
    let res = t
        .json(
            "DELETE",
            &format!("{P}/comment/{}/", again.as_str().unwrap()),
            Some(&token(&admin(&t.pool).await)),
            &json!({}),
        )
        .await;
    assert_eq!(res.general(), Some("comment deleted successfully"), "an Admin moderates");
    let left = t.get(&format!("{P}/{live}/"), Some(p.tok(2))).await.ok()["Project"]["comments"].clone();
    assert_eq!(left, json!([]), "no comment is left");
    p.drop(&t.pool).await;
}
