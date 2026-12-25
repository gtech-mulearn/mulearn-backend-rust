//! `manage-interns/interns/*`: onboard, read, edit, deactivate, reassign
//! and import interns.

use axum::body::Body;
use axum::http::{StatusCode, header};
use chrono::Duration;
use platform::sheet::{Sheet, XLSX, workbook};
use serde_json::{Value, json};

use super::{Cast, MI, start, today};
use crate::common::{Res, TestApp, multipart, request, token};

/// The muid of account `id`.
async fn muid(pool: &sqlx::MySqlPool, id: &str) -> String {
    sqlx::query_scalar("SELECT muid FROM `user` WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
}

/// The code of team `id`.
async fn code(pool: &sqlx::MySqlPool, id: &str) -> String {
    sqlx::query_scalar("SELECT code FROM intern_teams WHERE id = ?").bind(id).fetch_one(pool).await.unwrap()
}

/// `(team_id, intern_status, is_current)` of `user`'s newest membership.
async fn newest(pool: &sqlx::MySqlPool, user: &str) -> (String, String, bool) {
    sqlx::query_as(
        "SELECT team_id, intern_status, is_current FROM user_intern_team_link WHERE user_id = ?
          ORDER BY created_at DESC, is_current DESC LIMIT 1",
    )
    .bind(user)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn an_intern_is_onboarded_edited_and_deactivated() {
    let Some((t, core)) = start().await else { return };
    let t = &t;
    let mut cast = Cast::new(&t.pool, "mgi", 4).await;
    let (a, b) = (cast.team(&t.pool, true).await, cast.team(&t.pool, true).await);
    cast.join(&t.pool, &core, 0, &a, true).await;
    let admin = token(&cast.admin);
    let dates = (today().to_string(), (today() + Duration::days(40)).to_string());
    let body = |who: Value, team: &str| {
        let mut b = json!({"team_id": team, "join_date": dates.0, "end_date": dates.1});
        b.as_object_mut().unwrap().extend(who.as_object().unwrap().clone());
        b
    };
    let path = format!("{MI}/interns/");
    let res = t.json("POST", &path, Some(&admin), &json!({"team_id": a, "x": 1})).await;
    assert_eq!(res.response(), &json!({"x": ["Unknown field."]}));
    let res = t.json("POST", &path, Some(&admin), &body(json!({}), &a)).await;
    assert_eq!(
        (res.general(), res.response()),
        (Some("Either user_id or mu_id is required."), &json!({"user": ["Either user_id or mu_id is required."]}))
    );
    let res = t.json("POST", &path, Some(&admin), &body(json!({"mu_id": "nobody-here"}), &a)).await;
    res.assert_bad("No user found with this mu_id.");
    let res = t.json("POST", &path, Some(&admin), &body(json!({"user_id": cast.id(1)}), "no-team")).await;
    res.assert_bad("Team not found.");
    let res = t.json("POST", &path, Some(cast.tok(0)), &body(json!({"user_id": cast.id(1)}), &b)).await;
    res.assert_bad("You can only onboard interns into your own team.");
    let m1 = muid(&t.pool, cast.id(1)).await;
    let res = t.json("POST", &path, Some(cast.tok(0)), &body(json!({"mu_id": m1.to_uppercase()}), &a)).await;
    assert_eq!(res.general(), Some("Intern onboarded successfully."));
    let row = res.ok();
    assert_eq!(
        (row["user"].as_str(), row["status"].as_str(), row["is_lead"].as_bool()),
        (Some(cast.id(1)), Some("ACTIVE"), Some(false))
    );
    assert_eq!(row["team"]["id"], a);
    assert_eq!(row["roles"], json!(["Intern"]));
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>Intern<|=|>{}", cast.id(1))).await;
    t.json("POST", &path, Some(&admin), &body(json!({"user_id": cast.id(2)}), &a)).await.ok();

    // Reads.
    let one = t.get(&format!("{MI}/interns/{}/", cast.id(1)), Some(&admin)).await;
    assert_eq!(one.ok()["current_team"]["team"]["id"], a);
    assert_eq!(one.ok()["previous_teams"], json!([]));
    let res = t.get(&format!("{MI}/interns/?search={}", cast.mark), Some(&admin)).await;
    assert_eq!(res.ok()["data"].as_array().unwrap().len(), 3);
    let res = t.get(&format!("{MI}/interns/export/?team_id={a}"), Some(&admin)).await;
    assert_eq!(res.status, StatusCode::OK);
    let mut text = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&res.bytes[..]), &mut text).unwrap();
    assert!(text.starts_with("Full Name,MuID,Team,Team Code,Lead,Status,Join Date,End Date,Created At"), "{text}");
    assert!(text.contains(&m1));
    let res = t.get(&format!("{MI}/status/?team_id={a}"), Some(&admin)).await;
    assert_eq!(res.ok(), &json!({"ACTIVE": 3, "AT_RISK": 0, "ON_LEAVE": 0, "INACTIVE": 0, "total_interns": 3}));

    // Edits.
    let edit = |tok: &str, user: &str, body: Value| {
        let (tok, path) = (tok.to_owned(), format!("{MI}/interns/{user}/"));
        async move { t.json("PATCH", &path, Some(&tok), &body).await }
    };
    edit(&admin, cast.id(1), json!({"team_id": b}))
        .await
        .assert_bad("Use interns/reassign/ to change an intern's team.");
    edit(&admin, cast.id(1), json!({"role": "x"})).await.assert_bad("Use is_lead to make or remove a Lead.");
    edit(&admin, cast.id(1), json!({})).await.assert_bad("Send is_lead and/or end_date.");
    let res = edit(&admin, cast.id(1), json!({"status": "AT_RISK"})).await;
    res.assert_bad("A reason is required to change an intern's status.");
    let res = edit(&admin, cast.id(1), json!({"status": "ON_LEAVE", "reason": "x"})).await;
    res.assert_bad("ON_LEAVE can't be set by hand. Approve a leave request instead.");
    let res = edit(cast.tok(0), cast.id(1), json!({"is_lead": true})).await;
    res.assert_bad("Only an admin can make or remove a Lead.");
    edit(cast.tok(0), cast.id(0), json!({"end_date": dates.1}))
        .await
        .assert_bad("Leads can't change another Lead or themselves.");
    let res = edit(cast.tok(0), cast.id(1), json!({"status": "AT_RISK", "reason": "Missed a week."})).await;
    assert_eq!(
        (res.general(), res.ok()["status"].as_str()),
        (Some("Intern details updated successfully."), Some("AT_RISK"))
    );
    assert_eq!(res.ok()["status_reason"], "Missed a week.");
    let res = edit(&admin, cast.id(2), json!({"is_lead": true})).await;
    assert_eq!(res.ok()["is_lead"], true);
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>update<|=|>Intern Lead<|=|>{}", cast.id(2))).await;
    edit(&admin, cast.id(3), json!({"end_date": dates.1})).await.assert_bad("Intern not found.");

    // Deactivation.
    let del = |tok: &str, user: &str, body: Value| {
        let (tok, path) = (tok.to_owned(), format!("{MI}/interns/{user}/"));
        async move { t.json("DELETE", &path, Some(&tok), &body).await }
    };
    del(&admin, cast.id(1), json!({})).await.assert_bad("A reason is required to deactivate an intern.");
    del(cast.tok(0), cast.id(2), json!({"reason": "Done."}))
        .await
        .assert_bad("Leads can't change another Lead or themselves.");
    let res = del(cast.tok(0), cast.id(1), json!({"reason": "Left the program."})).await;
    assert_eq!(res.general(), Some("Intern deactivated successfully."));
    assert_eq!(newest(&t.pool, cast.id(1)).await, (a.clone(), "INACTIVE".to_owned(), false));
    t.upstream.wait_for_hook(&format!("bulk-role<|=|>delete<|=|>Intern<|=|>{}", cast.id(1))).await;
    let res = edit(&admin, cast.id(1), json!({"end_date": dates.1})).await;
    res.assert_bad("This intern was deactivated. Onboard them to bring them back.");
    let one = t.get(&format!("{MI}/interns/{}/", cast.id(1)), Some(&admin)).await;
    assert_eq!(
        (one.ok()["current_team"].clone(), one.ok()["previous_teams"][0]["exit_reason"].clone()),
        (Value::Null, json!("Left the program."))
    );
    t.get(&format!("{MI}/interns/{}/", cast.id(1)), Some(cast.tok(0))).await.assert_bad("Intern not found.");
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn a_reassignment_moves_current_interns_and_names_the_others() {
    let Some((t, core)) = start().await else { return };
    let t = &t;
    let mut cast = Cast::new(&t.pool, "mgr", 3).await;
    let (a, b, closed) =
        (cast.team(&t.pool, true).await, cast.team(&t.pool, true).await, cast.team(&t.pool, false).await);
    cast.join(&t.pool, &core, 0, &a, true).await;
    cast.join(&t.pool, &core, 1, &a, false).await;
    cast.join(&t.pool, &core, 2, &b, false).await;
    let admin = token(&cast.admin);
    let path = format!("{MI}/interns/reassign/");
    let end = (today() + Duration::days(20)).to_string();
    let post = |mut body: Value| {
        let (tok, path) = (admin.clone(), path.clone());
        if body.get("team_id").is_some() {
            body["end_date"] = json!(end);
        }
        async move { t.json("POST", &path, Some(&tok), &body).await }
    };
    let res = post(json!({"team_id": b})).await;
    assert_eq!(res.response()["user_ids"], json!(["This field is required."]));
    let res = post(json!({"user_ids": [], "team_id": b})).await;
    assert_eq!(res.response()["user_ids"], json!(["This list may not be empty."]));
    let res = post(json!({"user_ids": [cast.id(1)], "team_id": closed})).await;
    assert!(res.general().unwrap().ends_with("is inactive. Activate it first."), "{}", res.json);
    let res = post(json!({"user_ids": [cast.id(1), cast.admin.id], "team_id": b})).await;
    assert_eq!(res.response(), &json!({"not_current_user_ids": [cast.admin.id]}));
    let res = post(json!({"user_ids": [cast.id(0), cast.id(1), cast.id(2)], "team_id": b})).await;
    assert_eq!(res.general(), Some(format!("2 interns reassigned to {}.", cast.team_name(1)).as_str()));
    let m2 = muid(&t.pool, cast.id(2)).await;
    let m0 = muid(&t.pool, cast.id(0)).await;
    assert_eq!(res.ok()["moved_count"], 2);
    assert_eq!(res.ok()["already_in_team"], json!([m2]));
    assert_eq!(res.ok()["leads_moved"][0]["muid"], m0);
    assert_eq!(res.ok()["leads_moved"][0]["from_team"], cast.team_name(0));
    for i in 0..3 {
        assert_eq!(newest(&t.pool, cast.id(i)).await.0, b, "{i}");
    }
    let res = post(json!({"user_ids": [cast.id(1)], "team_id": b})).await;
    assert_eq!(
        res.general(),
        Some(format!("No interns reassigned; all are already in {}.", cast.team_name(1)).as_str())
    );
    cast.finish(&t.pool).await;
}

/// Uploads `bytes` to `interns/import/` as `name`.
async fn upload(t: &TestApp, tok: &str, name: &str, bytes: &[u8]) -> Res {
    let (content_type, body) = multipart("excel_file", Some(name), XLSX, bytes);
    let req = request("POST", &format!("{MI}/interns/import/"), Some(tok))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    t.call(req).await
}

/// A one-sheet workbook; `""` leaves a cell out.
fn sheet(rows: &[&[&str]]) -> Vec<u8> {
    let rows =
        rows.iter().map(|r| r.iter().map(|c| if c.is_empty() { Value::Null } else { json!(c) }).collect()).collect();
    workbook(&[Sheet { name: "Interns", rows }]).unwrap()
}

#[tokio::test]
async fn an_import_onboards_each_row_and_lists_the_refused_ones() {
    let Some((t, core)) = start().await else { return };
    let mut cast = Cast::new(&t.pool, "mgx", 5).await;
    let (a, b) = (cast.team(&t.pool, true).await, cast.team(&t.pool, true).await);
    cast.join(&t.pool, &core, 0, &a, true).await;
    cast.join(&t.pool, &core, 4, &a, false).await;
    let (ca, cb) = (code(&t.pool, &a).await, code(&t.pool, &b).await);
    let mut mu = Vec::new();
    for i in 0..5 {
        mu.push(muid(&t.pool, cast.id(i)).await);
    }
    let rows: Vec<Vec<String>> = vec![
        vec!["muid".into(), "team".into(), "lead".into(), "join_date".into(), "end_date".into()],
        vec![
            mu[1].clone(),
            ca.to_lowercase(),
            "no".into(),
            today().to_string(),
            (today() + Duration::days(9)).to_string(),
        ],
        vec![mu[1].to_uppercase(), ca.clone()],
        vec![mu[2].clone(), String::new()],
        vec![mu[2].clone(), ca.clone(), "yes".into()],
        vec![mu[3].clone(), cb.clone()],
        vec!["nobody-here".into(), ca.clone()],
        vec![mu[3].clone(), "NOPE".into()],
        vec![mu[4].clone(), ca.clone(), "maybe".into()],
        vec![mu[2].clone(), ca.clone(), String::new(), "soon".into()],
    ];
    let refs: Vec<Vec<&str>> = rows.iter().map(|r| r.iter().map(String::as_str).collect()).collect();
    let refs: Vec<&[&str]> = refs.iter().map(Vec::as_slice).collect();
    let res = upload(&t, cast.tok(0), "interns.xlsx", &sheet(&refs)).await;
    assert_eq!(res.general(), Some("Bulk intern import completed."));
    let failed: Vec<(u64, String)> = res.ok()["failed_rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["row"].as_u64().unwrap(), f["reason"].as_str().unwrap().to_owned()))
        .collect();
    let want = [
        (3, "Duplicate muid in file — already processed earlier in this upload."),
        (4, "Both 'muid' and 'team' values are required."),
        (5, "Only an admin can make a Lead."),
        (6, "You can only onboard interns into your own team."),
        (7, "No user found with this muid."),
        (8, "Duplicate muid in file — already processed earlier in this upload."),
        (9, "'lead' must be yes or no, not 'maybe'."),
        (10, "Duplicate muid in file — already processed earlier in this upload."),
    ];
    let want: Vec<(u64, String)> = want.iter().map(|(r, s)| (*r, (*s).to_owned())).collect();
    assert_eq!(failed, want, "{}", res.json);
    assert_eq!((res.ok()["success_count"].clone(), res.ok()["failed_count"].clone()), (json!(1), json!(8)));
    assert_eq!(newest(&t.pool, cast.id(1)).await, (a.clone(), "ACTIVE".to_owned(), true));

    let admin = token(&cast.admin);
    let (join, end) = (today().to_string(), (today() + Duration::days(9)).to_string());
    let more: [&[&str]; 3] = [
        &["MUID", "Team", "Lead", "join_date", "end_date"],
        &[mu[4].as_str(), ca.as_str(), "yes"],
        &[mu[3].as_str(), cb.as_str(), "", join.as_str(), end.as_str()],
    ];
    let res = upload(&t, &admin, "more.xlsx", &sheet(&more)).await;
    assert_eq!(
        (res.ok()["success_count"].clone(), res.ok()["promoted_count"].clone()),
        (json!(2), json!(1)),
        "{}",
        res.json
    );
    let res = upload(
        &t,
        &admin,
        "dates.xlsx",
        &sheet(&[&["muid", "team", "lead", "join_date"], &[mu[2].as_str(), ca.as_str(), "", "soon"]]),
    )
    .await;
    assert_eq!(res.ok()["failed_rows"][0]["reason"], "join_date and end_date must be dates (YYYY-MM-DD).");

    upload(&t, &admin, "interns.csv", &sheet(&[&["muid", "team"]]))
        .await
        .assert_bad("Invalid file type. Only .xlsx files are supported.");
    let res = upload(&t, &admin, "x.xlsx", &sheet(&[&["lead"], &["x"]])).await;
    res.assert_bad(
        "Missing required column(s): muid, team. Expected headers: muid, team, lead (optional), join_date, end_date.",
    );
    upload(&t, &admin, "x.xlsx", b"not a workbook")
        .await
        .assert_bad("Could not read the uploaded file. Please ensure it is a valid .xlsx file.");
    let (content_type, body) = multipart("file", Some("x.xlsx"), XLSX, &sheet(&[&["muid", "team"]]));
    let req = request("POST", &format!("{MI}/interns/import/"), Some(&admin))
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from(body))
        .unwrap();
    t.call(req).await.assert_bad("No file uploaded. Please attach an Excel file with key 'excel_file'.");
    let res = t.get(&format!("{MI}/interns/import/template/"), Some(&admin)).await;
    assert_eq!((res.status, res.headers[header::CONTENT_TYPE].to_str().unwrap()), (StatusCode::OK, XLSX));
    cast.finish(&t.pool).await;
}

#[tokio::test]
async fn admins_make_close_and_reopen_teams_and_a_lead_edits_their_own() {
    let Some((t, core)) = start().await else { return };
    let t = &t;
    let mut cast = Cast::new(&t.pool, "mgt", 2).await;
    let own = cast.team(&t.pool, true).await;
    cast.join(&t.pool, &core, 0, &own, true).await;
    let admin = token(&cast.admin);
    let path = format!("{MI}/teams/");
    let code = format!("Q{}", &uuid::Uuid::new_v4().simple().to_string()[..8]).to_uppercase();
    let res = t.json("POST", &path, Some(&admin), &json!({"name": "x", "code": "a"})).await;
    assert_eq!(res.response()["code"], json!(["Code must be 2-10 letters or digits."]));
    let res = t.json("POST", &path, Some(&admin), &json!({"code": code})).await;
    assert_eq!(res.response()["name"], json!(["This field is required."]));
    let name = format!("{} made", cast.mark);
    let res = t
        .json("POST", &path, Some(&admin), &json!({"name": name, "code": code.to_lowercase(), "description": "Ours."}))
        .await;
    assert_eq!(res.general(), Some("Team created successfully."));
    let made = res.ok()["id"].as_str().unwrap().to_owned();
    cast.teams.push(made.clone());
    assert_eq!((res.ok()["code"].as_str(), res.ok()["is_active"].as_bool()), (Some(code.as_str()), Some(true)));
    let res = t.json("POST", &path, Some(&admin), &json!({"name": "again", "code": code})).await;
    assert_eq!(res.response()["code"], json!([format!("Code '{code}' is already used by {name}.")]));

    let lead_edit = |team: &str, body: Value| {
        let (tok, path) = (cast.tok(0).to_owned(), format!("{MI}/teams/{team}/"));
        async move { t.json("PATCH", &path, Some(&tok), &body).await }
    };
    lead_edit(&own, json!({"name": "mine"})).await.assert_bad("Only an admin can change a team's name or code.");
    lead_edit(&made, json!({"description": "x"})).await.assert_bad("You can only edit your own team.");
    let res = lead_edit(&own, json!({"description": "Edited by the Lead."})).await;
    assert_eq!(
        (res.general(), res.ok()["description"].as_str()),
        (Some("Team updated successfully."), Some("Edited by the Lead."))
    );
    let res = t.get(&path, Some(cast.tok(0))).await;
    let ids: Vec<&str> = res.ok()["data"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, [own.as_str()], "a Lead lists their own team");
    let res = t.get(&format!("{MI}/teams/{own}/"), Some(cast.tok(0))).await;
    res.assert_bad("Only an admin can view a team by id. Use teams/ to see your own team.");
    let res = t.get(&format!("{MI}/teams/{own}/"), Some(&admin)).await;
    assert_eq!(res.ok()["member_count"], 1);
    assert_eq!(res.ok()["leads"][0]["full_name"], cast.name(0));

    let res = t.json("DELETE", &format!("{MI}/teams/{own}/"), Some(&admin), &json!({})).await;
    assert_eq!((res.status.as_u16(), res.response().clone()), (409, json!({"member_count": 1})));
    let res = t.json("DELETE", &format!("{MI}/teams/{made}/"), Some(&admin), &json!({})).await;
    assert_eq!((res.general(), res.ok()), (Some("Team deactivated."), &json!({"ended_memberships": 0})));
    let res = t.json("POST", &format!("{MI}/teams/{made}/activate/"), Some(&admin), &json!({})).await;
    res.ok();
    let res = t.json("POST", &format!("{MI}/teams/{made}/activate/"), Some(&admin), &json!({})).await;
    res.assert_bad("Team is already active.");
    t.json("POST", &format!("{MI}/teams/no-team/activate/"), Some(&admin), &json!({}))
        .await
        .assert_bad("Team not found.");
    cast.finish(&t.pool).await;
}
