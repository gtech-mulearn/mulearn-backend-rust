//! The Admins' routes: `summary/`, `list/`, `{company_id}/` and
//! `verify/{company_id}/`, behind `company.view` and `company.verify`. Verification links
//! a new organisation (only through `company.org_id`, W4-COM-26), the
//! owner's membership and role (W4-COM-3, W4-COM-20); approval clears the
//! rejection reason; a deactivated company is reactivated, not verified
//! (W4-COM-30).

use axum::http::StatusCode;
use companies::admin::{NOT_FOUND, REASON_REQUIRED};
use companies::lifecycle::{ALREADY_VERIFIED, IS_DEACTIVATED};
use platform::form::REQUIRED;
use platform::permission::ROLE_REQUIRED_MESSAGE;
use serde_json::{Value, json};

use super::{C, Crew, audits, coded, column, company, done, fields, mark, note, notes};
use crate::common::{TestApp, adding_accounts, admin, assert_whole_keys, fraction, settled, token};
use crate::projects::assert_failure;

#[tokio::test]
async fn every_admin_route_needs_the_permission() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "adm", 1).await;
    let (id, _) = company(&t.pool, &crew.users[0], "pending", &mark("adm")).await;
    for (method, path) in [
        ("GET", format!("{C}/summary/")),
        ("GET", format!("{C}/list/")),
        ("GET", format!("{C}/{id}/")),
        ("PATCH", format!("{C}/verify/{id}/")),
        ("POST", format!("{C}/{id}/deactivate/")),
        ("POST", format!("{C}/{id}/reactivate/")),
    ] {
        let res = t.json(method, &path, Some(crew.tok(0)), &json!({"status": "verified"})).await;
        assert_failure(&res, StatusCode::FORBIDDEN, ROLE_REQUIRED_MESSAGE);
    }
    assert_eq!(column(&t.pool, "company", "status", &id).await.as_deref(), Some("pending"));
    crate::projects::assert_405(
        &t,
        Some(crew.tok(0)),
        &[
            ("POST", format!("{C}/summary/")),
            ("POST", format!("{C}/list/")),
            ("PATCH", format!("{C}/{id}/")),
            ("POST", format!("{C}/verify/{id}/")),
            ("GET", format!("{C}/{id}/deactivate/")),
            ("GET", format!("{C}/{id}/reactivate/")),
        ],
    )
    .await;
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn the_summary_counts_in_one_answer() {
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    let counts = || async {
        let (total, verified, pending, rejected, deactivated, jobs, tasks): (i64, i64, i64, i64, i64, i64, i64) =
            sqlx::query_as(
                "SELECT COUNT(*), CAST(SUM(status = 'verified') AS SIGNED), CAST(SUM(status = 'pending') AS SIGNED),
                        CAST(SUM(status = 'rejected') AS SIGNED), CAST(SUM(status = 'deactivated') AS SIGNED),
                        (SELECT COUNT(*) FROM company_jobs WHERE is_deleted = 0),
                        (SELECT COUNT(*) FROM task_list WHERE submitted_by_company_id IS NOT NULL AND is_deleted = 0)
                   FROM company",
            )
            .fetch_one(&t.pool)
            .await
            .unwrap();
        json!({"total_companies": total, "verified_companies": verified, "pending_companies": pending,
               "rejected_companies": rejected, "deactivated_companies": deactivated, "total_jobs": jobs,
               "total_company_tasks": tasks})
    };
    let ((), got) = settled(counts, || async {
        let res = t.get(&format!("{C}/summary/"), Some(&tok)).await;
        assert_eq!(res.general(), None, "{}", res.json);
        let body = res.ok().clone();
        ((), body)
    })
    .await;
    assert!(got["total_companies"].as_i64().unwrap() > 0);
}

fn names(res: &Value) -> Vec<String> {
    res["data"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn the_list_filters_searches_and_orders() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    let crew = Crew::new(&t.pool, "adml", 3).await;
    let mk = mark("adml");
    let (a, b, c) = (format!("{mk}a"), format!("{mk}b"), format!("{mk}c"));
    let (_, _) = company(&t.pool, &crew.users[0], "pending", &a).await;
    let (bid, _) = company(&t.pool, &crew.users[1], "verified", &b).await;
    let (_, _) = company(&t.pool, &crew.users[2], "rejected", &c).await;
    let (district, state, country): (String, String, String) = sqlx::query_as(
        "SELECT d.id, z.state_id, s.country_id FROM district d JOIN zone z ON z.id = d.zone_id
           JOIN state s ON s.id = z.state_id ORDER BY d.id LIMIT 1",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE company SET district_id = ?, industry_sector = 'Fintech', company_size = '11-50' WHERE id = ?")
        .bind(&district)
        .bind(&bid)
        .execute(&t.pool)
        .await
        .unwrap();
    let list = |q: String| {
        let (t, tok, mk) = (&t, &tok, &mk);
        async move { t.get(&format!("{C}/list/?search={mk}{q}"), Some(tok)).await }
    };
    let res = list(String::new()).await;
    assert_eq!(names(res.ok()), [c.clone(), b.clone(), a.clone()], "newest request first");
    assert_eq!(res.ok()["pagination"]["count"], 3);
    assert_eq!(names(list("&sortBy=name".into()).await.ok()), [a.clone(), b.clone(), c.clone()]);
    assert_eq!(names(list("&sortBy=-name".into()).await.ok()), [c.clone(), b.clone(), a.clone()]);
    for q in [
        "&status=verified".to_owned(),
        "&industry_sector=Fintech".to_owned(),
        "&company_size=11-50".to_owned(),
        format!("&district_id={district}"),
        format!("&state_id={state}"),
        format!("&country_id={country}"),
    ] {
        assert_eq!(names(list(q.clone()).await.ok()), [b.as_str()], "{q}");
    }
    let res = t.get(&format!("{C}/list/?search={b}"), Some(&tok)).await;
    let item = &res.ok()["data"][0];
    let keys: Vec<&str> = item.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "id",
            "name",
            "slug",
            "status",
            "email",
            "company_user_id",
            "company_user_name",
            "industry_sector",
            "company_size",
            "location",
            "district_name",
            "state_name",
            "country_name",
            "verification_requested_at",
            "verified_at",
        ]
    );
    assert_eq!((&item["id"], &item["company_user_id"]), (&json!(bid), &json!(crew.id(1))));
    assert!(item["district_name"].is_string() && item["state_name"].is_string() && item["country_name"].is_string());
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn the_detail_shows_the_review_fields() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let tok = token(&admin(&t.pool).await);
    let crew = Crew::new(&t.pool, "admd", 1).await;
    let (id, _) = company(&t.pool, &crew.users[0], "pending", &mark("admd")).await;
    sqlx::query("UPDATE company SET legal_name = 'Acme Pvt', registration_number = 'R-1', tax_id = 'T-1' WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = t.get(&format!("{C}/{id}/"), Some(&tok)).await;
    let d = res.ok();
    assert_eq!(d["id"], json!(id));
    let review = [&d["verification_document_url"], &d["legal_name"], &d["registration_number"], &d["tax_id"]];
    assert_eq!(review, [&json!(super::DOC), &json!("Acme Pvt"), &json!("R-1"), &json!("T-1")], "W4-COM-5");
    coded(&t.get(&format!("{C}/no-such-company/"), Some(&tok)).await, 404, NOT_FOUND);
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn verifying_and_rejecting_a_registration() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let admin = admin(&t.pool).await;
    let tok = token(&admin);
    let crew = Crew::new(&t.pool, "admv", 1).await;
    let m = mark("admv");
    let (id, decoy) = company(&t.pool, &crew.users[0], "pending", &m).await;
    sqlx::query("UPDATE company SET org_id = NULL WHERE id = ?").bind(&id).execute(&t.pool).await.unwrap();
    let verify = format!("{C}/verify/{id}/");
    let send = |body: Value| {
        let (t, tok, verify) = (&t, &tok, &verify);
        async move { t.json("PATCH", verify, Some(tok), &body).await }
    };
    fields(&send(json!({})).await, json!({"status": [REQUIRED]}));
    fields(&send(json!({"status": "approved"})).await, json!({"status": ["\"approved\" is not a valid choice."]}));
    fields(&send(json!({"status": "Verified"})).await, json!({"status": ["\"Verified\" is not a valid choice."]}));
    fields(&send(json!({"status": "rejected"})).await, json!({"non_field_errors": [REASON_REQUIRED]}));
    fields(&send(json!({"status": "verified", "note": 1})).await, json!({"note": ["Unknown field."]}));
    sqlx::query("UPDATE company SET verification_document_url = NULL WHERE id = ?")
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    let no_document = "This company has not submitted a verification document and cannot be verified.";
    fields(&send(json!({"status": "verified"})).await, json!({"non_field_errors": [no_document]}));
    sqlx::query("UPDATE company SET verification_document_url = ? WHERE id = ?")
        .bind(super::DOC)
        .bind(&id)
        .execute(&t.pool)
        .await
        .unwrap();
    done(
        &send(json!({"status": "rejected", "rejection_reason": " Blurry scan "})).await,
        "Company status updated to rejected successfully.",
    );
    assert_eq!(column(&t.pool, "company", "rejection_reason", &id).await.as_deref(), Some("Blurry scan"));
    done(&send(json!({"status": "verified"})).await, "Company status updated to verified successfully.");
    assert_eq!(column(&t.pool, "company", "status", &id).await.as_deref(), Some("verified"));
    assert_eq!(column(&t.pool, "company", "rejection_reason", &id).await, None, "owner ruling Q6");
    assert_eq!(column(&t.pool, "company", "verified_by", &id).await, Some(admin.id.clone()));
    assert_eq!(fraction(&t.pool, "company", "verified_at", &id).await, Some(0), "whole seconds");
    assert_whole_keys(&t.pool, &id).await;
    let org = column(&t.pool, "company", "org_id", &id).await.unwrap();
    assert_ne!(org, decoy, "W4-COM-26");
    let (title, org_type, code, by): (String, String, String, String) =
        sqlx::query_as("SELECT title, org_type, code, created_by FROM organization WHERE id = ?")
            .bind(&org)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!((title, org_type, code.len(), by), (m.clone(), "Company".to_owned(), 12, admin.id.clone()));
    let member: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM user_organization_link WHERE user_id = ? AND org_id = ? AND verified")
            .bind(crew.id(0))
            .bind(&org)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(member, 1);
    let role: (bool, bool) = sqlx::query_as(
        "SELECT rl.verified, rl.is_active FROM user_role_link rl JOIN role r ON r.id = rl.role_id
          WHERE rl.user_id = ? AND r.title = 'Company'",
    )
    .bind(crew.id(0))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(role, (true, true), "W4-COM-20");
    let to = |s: &str| json!({"status": s});
    let mut written = audits(&t.pool, &id).await;
    written.sort_by_key(|(_, _, old, _)| old.to_string());
    assert_eq!(
        written,
        [
            ("COMPANY_VERIFY".to_owned(), admin.id.clone(), to("pending"), to("rejected")),
            ("COMPANY_VERIFY".to_owned(), admin.id.clone(), to("rejected"), to("verified")),
        ]
    );
    assert_eq!(
        notes(&t.pool, crew.id(0), &id).await,
        [
            note("Company Registration Rejected", &format!("\"{m}\"'s registration was rejected.")),
            note("Company Verified", &format!("\"{m}\" has been verified.")),
        ]
    );
    send(json!({"status": "verified"})).await.assert_bad(ALREADY_VERIFIED);
    sqlx::query("UPDATE company SET status = 'deactivated' WHERE id = ?").bind(&id).execute(&t.pool).await.unwrap();
    send(json!({"status": "verified"})).await.assert_bad(IS_DEACTIVATED);
    assert_eq!(column(&t.pool, "company", "status", &id).await.as_deref(), Some("deactivated"), "W4-COM-30");
    let gone = t.json("PATCH", &format!("{C}/verify/no-such-company/"), Some(&tok), &json!({})).await;
    coded(&gone, 404, NOT_FOUND);
    crew.drop(&t.pool).await;
}
