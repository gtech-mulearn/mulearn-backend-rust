//! Task channels (`dashboard/channels/`): Django's paged rows, the
//! snowflake rule (W4-CAT-3), the unique name, the error shapes of create
//! (`message.general`) and edit (`message`), the audit rows, the refusal
//! while a task uses one (W4-CAT-2) and 405 for the combinations Django
//! answered with a 500 (W4-CAT-1).

use axum::http::StatusCode;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use platform::time::drf_datetime;
use serde_json::{Value, json};
use sqlx::MySqlPool;

use super::{assert_405, audits, channel_lock, drop_audits, drop_tasks, hidden_task, mark};
use crate::common::{TestApp, admin, someone, token};

const P: &str = "dashboard/channels";
const NOT_SNOWFLAKE: &str = "Must be a Discord channel id: 17 to 20 digits.";

/// The channels `WHERE filter` by id, as `ChannelListSerializer` writes them.
async fn expected(pool: &MySqlPool, filter: &str, bind: &str) -> Vec<Value> {
    type Row = (String, Option<String>, Option<String>, String, String, chrono::NaiveDateTime, chrono::NaiveDateTime);
    let sql = format!(
        "SELECT c.id, cu.full_name, uu.full_name, c.name, c.discord_id, c.updated_at, c.created_at
           FROM channel c LEFT JOIN user cu ON cu.id = c.created_by LEFT JOIN user uu ON uu.id = c.updated_by
          WHERE {filter} ORDER BY c.id"
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(sql)).bind(bind).fetch_all(pool).await.unwrap();
    rows.into_iter()
        .map(|(id, cb, ub, name, d, u, c)| {
            json!({"id": id, "created_by": cb, "updated_by": ub, "name": name, "discord_id": d,
                   "updated_at": drf_datetime(u), "created_at": drf_datetime(c)})
        })
        .collect()
}

/// Removes the marked channels and their audit rows.
async fn cleanup(pool: &MySqlPool, mark: &str) {
    let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM channel WHERE name LIKE CONCAT(?, '%')")
        .bind(mark)
        .fetch_all(pool)
        .await
        .unwrap();
    drop_audits(pool, &ids).await;
    sqlx::query("DELETE FROM channel WHERE name LIKE CONCAT(?, '%')").bind(mark).execute(pool).await.unwrap();
}

#[tokio::test]
async fn channels_are_written_with_snowflakes_audited_and_kept_while_tasks_use_them() {
    let _lock = channel_lock().await;
    let Some(t) = TestApp::start().await else { return };
    let (pool, m) = (&t.pool, mark("ch"));
    let by = admin(pool).await;
    let (tok, plain) = (token(&by), token(&someone(pool).await));
    let flake = "123456789012345678";
    let body = json!({"name": format!(" {m}a "), "discord_id": flake});
    let res = t.json("POST", &format!("{P}/"), Some(&plain), &body).await;
    assert_eq!((res.status, res.general()), (StatusCode::FORBIDDEN, Some(ROLE_REQUIRED_MESSAGE)));
    // The id the dashboard's edit used to send is refused (W4-CAT-3).
    let uuid = uuid::Uuid::new_v4().to_string();
    let res = t.json("POST", &format!("{P}/"), Some(&tok), &json!({"name": format!("{m}a"), "discord_id": uuid})).await;
    assert_eq!(res.json["message"]["general"], json!([{"discord_id": [NOT_SNOWFLAKE]}]), "{}", res.json);
    let res = t.json("POST", &format!("{P}/"), Some(&tok), &json!({})).await;
    assert_eq!(
        res.json["message"]["general"],
        json!([{"name": ["This field is required."], "discord_id": ["This field is required."]}])
    );

    // Created: the name as sent in the message, as stored in the answer.
    let res = t.json("POST", &format!("{P}/"), Some(&tok), &body).await;
    assert_eq!(res.general(), Some(format!(" {m}a  Channel created successfully").as_str()), "{}", res.json);
    assert_eq!(res.ok(), &json!({"name": format!("{m}a"), "discord_id": flake}));
    let id: String = sqlx::query_scalar("SELECT id FROM channel WHERE name = ?")
        .bind(format!("{m}a"))
        .fetch_one(pool)
        .await
        .unwrap();
    let (action, actor, _, new) = audits(pool, "channel", &id).await.remove(0);
    assert_eq!((action.as_str(), actor, new), ("CHANNEL_CREATE", by.id.clone(), res.ok().clone()));
    let res =
        t.json("POST", &format!("{P}/"), Some(&tok), &json!({"name": format!("{m}A"), "discord_id": flake})).await;
    assert_eq!(res.json["message"]["general"], json!([{"name": ["channel with this name already exists."]}]));

    // The list: Django's rows and paging, found by the Discord id too.
    let res = t.get(&format!("{P}/?search={m}"), Some(&plain)).await;
    assert_eq!(res.ok()["data"], json!(expected(pool, "c.name LIKE ?", &format!("%{m}%")).await));
    assert_eq!(res.ok()["pagination"]["count"], 1);
    assert_eq!(t.get(&format!("{P}/"), None).await.json["statusCode"], 1000);

    // Edits: errors in `message`, the new name in the answer.
    let one = format!("{P}/{id}/");
    let res = t.json("PUT", &one, Some(&tok), &json!({"discord_id": id})).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json["message"], json!({"general": [], "discord_id": [NOT_SNOWFLAKE]}));
    let res = t.json("PUT", &one, Some(&tok), &json!({"name": format!("{m}b")})).await;
    assert_eq!(res.general(), Some(format!("{m}b Edited Successfully").as_str()), "{}", res.json);
    assert_eq!(res.ok(), &json!({}));
    let edit = audits(pool, "channel", &id).await.remove(1);
    assert_eq!(
        (edit.0.as_str(), edit.2, edit.3),
        ("CHANNEL_UPDATE", json!({"name": format!("{m}a")}), json!({"name": format!("{m}b")}))
    );
    t.json("PUT", &format!("{P}/nope/"), Some(&tok), &json!({})).await.assert_bad("Invalid channels id");

    // A task of the channel holds it (W4-CAT-2: Django deleted the tasks).
    let task = hidden_task(pool, &by, &format!("{m}t"), Some(&id)).await;
    t.json("DELETE", &one, Some(&tok), &Value::Null)
        .await
        .assert_bad("This channel is in use (tasks: 1) and cannot be deleted.");
    let kept: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM task_list WHERE id = ?").bind(&task).fetch_one(pool).await.unwrap();
    assert_eq!(kept, 1);
    drop_tasks(pool, &[task]).await;
    let res = t.json("DELETE", &one, Some(&tok), &Value::Null).await;
    assert_eq!(res.general(), Some(format!("{m}b Deleted Successfully").as_str()), "{}", res.json);
    let last = audits(pool, "channel", &id).await.pop().unwrap();
    assert_eq!(
        (last.0.as_str(), last.2, last.3),
        ("CHANNEL_DELETE", json!({"name": format!("{m}b"), "discord_id": flake}), Value::Null)
    );
    t.json("DELETE", &one, Some(&tok), &Value::Null).await.assert_bad("Invalid channels id");

    let combos = [("PUT", format!("{P}/")), ("DELETE", format!("{P}/")), ("GET", one.clone()), ("POST", one.clone())];
    assert_405(&t, &tok, &combos).await;
    drop_audits(pool, &[id]).await;
    cleanup(pool, &m).await;
}
