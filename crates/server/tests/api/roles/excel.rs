//! `POST bulk-assign-excel/` and `GET base-template/`: roles from a sheet,
//! and the sheet to fill in.

use std::io::Cursor;

use axum::body::Body;
use axum::http::{StatusCode, header};
use calamine::{Data, Reader, Xlsx};
use platform::sheet::{Sheet, XLSX, workbook};
use serde_json::{Value, json};

use super::{R, audits, drop_marked, link, mark, name, role, role_id};
use crate::common::{Res, TestApp, adding_accounts, admin, multipart, request, someone, token};
use crate::interns::{Cast, today};
use crate::mentors::{Team, apps_of, holds_mentor_role};

const OWN: &str = "You can't change your own roles. Ask another admin.";

/// Uploads `bytes` as field `field`.
async fn upload(t: &TestApp, tok: &str, field: &str, bytes: &[u8]) -> Res {
    let (content_type, body) = multipart(field, Some("roles.xlsx"), XLSX, bytes);
    let req = request("POST", &format!("{R}/bulk-assign-excel/"), Some(tok))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    t.call(req).await
}

/// A one-sheet workbook.
fn sheet(rows: &[Vec<Value>]) -> Vec<u8> {
    workbook(&[Sheet { name: "Sheet1", rows: rows.to_vec() }]).unwrap()
}

/// A row of text cells; `""` leaves the cell out.
fn row(cells: &[&str]) -> Vec<Value> {
    cells.iter().map(|c| if c.is_empty() { Value::Null } else { json!(c) }).collect()
}

/// Cell texts, as [`cells`] reads them.
fn texts(cells: &[&str]) -> Vec<String> {
    cells.iter().map(|c| (*c).to_owned()).collect()
}

/// The `muid` of account `id`.
async fn muid(pool: &sqlx::MySqlPool, id: &str) -> String {
    sqlx::query_scalar("SELECT muid FROM `user` WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
}

/// The row errors of the first sheet in
/// [`each_row_takes_its_titles_flow_and_the_refused_rows_are_listed`].
fn refusals(mu: &[String], own: &str, held: &str) -> Vec<(String, String)> {
    let refusal = |title: &str| {
        format!(
            "The '{title}' role cannot be bulk-assigned because it requires additional provisioning. \
             Use POST /dashboard/roles/user-role/ instead."
        )
    };
    let admins =
        "The 'Admins' role cannot be bulk-assigned. Grant it one user at a time with POST /dashboard/roles/user-role/.";
    vec![
        (mu[0].clone(), "Duplicate entry".to_owned()),
        (mu[2].clone(), "team is required for the Intern and Intern Lead roles.".to_owned()),
        (mu[2].clone(), "No team with code 'NOPE'.".to_owned()),
        ("nobody-here".to_owned(), "Invalid user muid: nobody-here".to_owned()),
        (mu[3].clone(), "Invalid role: No such role".to_owned()),
        (mu[3].clone(), admins.to_owned()),
        (mu[3].clone(), refusal("Company")),
        (own.to_owned(), OWN.to_owned()),
        (mu[3].clone(), format!("User {} already has role {held}", mu[3])),
    ]
}

#[tokio::test]
async fn each_row_takes_its_titles_flow_and_the_refused_rows_are_listed() {
    let Some((t, core)) = crate::interns::start().await else { return };
    let mut cast = Cast::new(&t.pool, "rxe", 4).await;
    let mentor = Team::new(&t.pool, "rxm", 1).await;
    let tok = token(&cast.admin);
    let m = mark();
    let (plain, held) = (format!("{m} sheet"), format!("{m} held"));
    let plain_id = role(&t.pool, &plain, &cast.admin).await;
    let held_id = role(&t.pool, &held, &cast.admin).await;
    let team = cast.team(&t.pool, true).await;
    let code: String =
        sqlx::query_scalar("SELECT code FROM intern_teams WHERE id = ?").bind(&team).fetch_one(&t.pool).await.unwrap();
    let mut mu = Vec::new();
    for i in 0..4 {
        mu.push(muid(&t.pool, cast.id(i)).await);
    }
    let mentor_muid = muid(&t.pool, mentor.id(0)).await;
    let own = muid(&t.pool, &cast.admin.id).await;
    link(&t.pool, &cast.users[3], &held_id, false).await;
    let (join, end) = (today().to_string(), (today() + chrono::Duration::days(30)).to_string());
    let rows = [
        row(&["muid", "role", "team", "join_date", "end_date"]),
        row(&[&mu[0].to_uppercase(), &plain]),
        row(&[&mu[0], &plain, "", "", "x"]),
        row(&[&mu[1], "Intern", &code.to_lowercase(), &join, &end]),
        row(&[&mu[2], "Intern"]),
        row(&[&mu[2], "Intern Lead", "NOPE"]),
        row(&[&mentor_muid, "Mentor"]),
        row(&[" ", " "]),
        row(&["nobody-here", &plain]),
        row(&[&mu[3], "No such role"]),
        row(&[&mu[3], "Admins"]),
        row(&[&mu[3], "Company"]),
        row(&[&own, &plain]),
        row(&[&mu[3], &held]),
    ];
    let res = upload(&t, &tok, "user_roles_list", &sheet(&rows)).await;
    let body = res.ok();
    let names = (name(&t.pool, &cast.users[0]).await, name(&t.pool, mentor.user(0)).await);
    let intern = role_id(&t.pool, "Intern").await;
    assert_eq!(
        body["Success"],
        json!([
            {"user": cast.id(1), "role": intern},
            {"user": names.1, "role": "Mentor"},
            {"user": names.0, "role": plain},
        ])
    );
    let errors: Vec<(String, String)> = body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["muid"].as_str().unwrap().to_owned(), e["error"].as_str().unwrap().to_owned()))
        .collect();
    assert_eq!(errors, refusals(&mu, &own, &held));
    assert_eq!((body["success_count"].clone(), body["error_count"].clone()), (json!(3), json!(9)));
    assert_eq!(
        body["Failed"][0],
        json!({"muid": mu[0], "role": plain, "team": null, "join_date": null, "end_date": "x", "error": "Duplicate entry"})
    );
    assert_eq!(
        body["Failed"][1],
        json!({"muid": mu[2], "role": "Intern", "team": "", "error": "team is required for the Intern and Intern Lead roles."})
    );

    let made: Vec<(String, bool)> =
        sqlx::query_as("SELECT id, verified FROM user_role_link WHERE user_id = ? AND role_id = ?")
            .bind(cast.id(0))
            .bind(&plain_id)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(made.len(), 1);
    assert!(made[0].1);
    assert_eq!(audits(&t.pool, &made[0].0).await[0].0, "ROLE_LINK_VERIFY");
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>{plain}<|=|>{}", cast.id(0))).await;
    assert!(core.permissions.roles(cast.id(0)).await.unwrap().contains(&plain));
    let tenure: (chrono::NaiveDate, chrono::NaiveDate) =
        sqlx::query_as("SELECT join_date, end_date FROM user_intern_team_link WHERE user_id = ? AND is_current = 1")
            .bind(cast.id(1))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!((tenure.0.to_string(), tenure.1.to_string()), (join, end));
    let apps = apps_of(&t.pool, mentor.id(0)).await;
    assert_eq!((apps.len(), apps[0].1.as_str()), (1, "APPROVED"));
    assert!(holds_mentor_role(&t.pool, mentor.id(0)).await, "D-Q2: the mentors crate grants it");
    let res =
        upload(&t, &tok, "user_roles_list", &sheet(&[row(&["muid", "role"]), row(&[&mentor_muid, "Mentor"])])).await;
    let again = format!("User {mentor_muid} already has role Mentor");
    assert_eq!(res.ok()["errors"], json!([{"muid": mentor_muid, "role": "Mentor", "error": again}]));

    drop_marked(&t.pool, &m).await;
    mentor.drop(&t.pool).await;
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn the_file_is_checked_before_any_row() {
    let Some(t) = TestApp::start().await else { return };
    let _accounts = adding_accounts().await;
    let tok = token(&admin(&t.pool).await);
    let ok = sheet(&[row(&["muid", "role"])]);
    upload(&t, &tok, "file", &ok).await.assert_bad("File not found.");
    upload(&t, &tok, "user_roles_list", b"not a workbook")
        .await
        .assert_bad("Could not read the uploaded file. Please ensure it is a valid .xlsx file.");
    upload(&t, &tok, "user_roles_list", &sheet(&[])).await.assert_bad("Empty csv file.");
    let res = upload(&t, &tok, "user_roles_list", &sheet(&[row(&["muid"]), row(&["x"])])).await;
    res.assert_bad("role does not exist in the file.");
    let res = upload(&t, &tok, "user_roles_list", &sheet(&[row(&["role", "x"]), row(&["x", "y"])])).await;
    res.assert_bad("muid does not exist in the file.");
    let mut long = vec![row(&["muid", "role"])];
    long.extend((0..501).map(|i| row(&[&format!("m{i}"), "r"])));
    upload(&t, &tok, "user_roles_list", &sheet(&long)).await.assert_bad("A file may hold at most 500 rows.");
    let big = vec![b'x'; 2 * 1024 * 1024 + 1];
    upload(&t, &tok, "user_roles_list", &big).await.assert_bad("A file may hold at most 2 MiB.");
    let res = upload(&t, &tok, "user_roles_list", &sheet(&[row(&["muid", "role"]), row(&["nobody", "nothing"])])).await;
    assert_eq!(res.ok()["errors"][0]["error"], "Invalid user muid: nobody");
    let res = upload(&t, &token(&someone(&t.pool).await), "user_roles_list", &ok).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

/// The cells of sheet `name`, as text.
fn cells(book: &mut Xlsx<Cursor<Vec<u8>>>, name: &str) -> Vec<Vec<String>> {
    let range = book.worksheet_range(name).unwrap();
    range
        .rows()
        .map(|r| r.iter().map(|c| if let Data::String(s) = c { s.clone() } else { String::new() }).collect())
        .collect()
}

#[tokio::test]
async fn the_template_names_the_columns_the_roles_and_the_active_teams() {
    let Some(t) = TestApp::start().await else { return };
    let mut cast = Cast::new(&t.pool, "rxt", 0).await;
    let tok = token(&cast.admin);
    let (open, closed) = (cast.team(&t.pool, true).await, cast.team(&t.pool, false).await);
    let code = |id: String| {
        let pool = t.pool.clone();
        async move {
            sqlx::query_scalar::<_, String>("SELECT code FROM intern_teams WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap()
        }
    };
    let (open, closed) = (code(open).await, code(closed).await);
    let res = t.get(&format!("{R}/base-template/"), Some(&tok)).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CONTENT_TYPE], XLSX);
    assert!(res.headers[header::CONTENT_DISPOSITION].to_str().unwrap().contains("role_base_template.xlsx"));
    let mut book = Xlsx::new(Cursor::new(res.bytes.to_vec())).unwrap();
    assert_eq!(cells(&mut book, "Sheet1"), [texts(&["muid", "role", "team", "join_date", "end_date"])]);
    let defs = cells(&mut book, "Data Definitions");
    assert_eq!(defs[0], texts(&["role", "team"]));
    // Other tests add and drop roles meanwhile, so the seeded titles are checked, not the whole list.
    let listed: Vec<String> = defs[1..].iter().map(|r| r[0].clone()).filter(|s| !s.is_empty()).collect();
    for title in ["Admins", "Intern", "Intern Lead", "Mentor", "Company", "Student"] {
        assert!(listed.iter().any(|l| l == title), "{title} listed: {listed:?}");
    }
    let teams: Vec<&String> = defs[1..].iter().filter_map(|r| r.get(1)).filter(|s| !s.is_empty()).collect();
    assert!(teams.contains(&&open) && !teams.contains(&&closed), "only active teams");
    let res = t.get(&format!("{R}/base-template/"), Some(&token(&someone(&t.pool).await))).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    cast.finish(&t.pool).await;
}
