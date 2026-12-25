//! The career lab (`dashboard/career-lab/hiring/`): Admins and Associates
//! keep the hiring posts, links are `http(s)` only (W4-CAR-4), the export
//! streams every column (W4-CAR-1), and an import checks every row within
//! its limits (E-Q8, W4-CAR-3).

use std::fmt::Write as _;
use std::io::Read as _;

use axum::body::Body;
use axum::http::{StatusCode, header};
use career_lab::admin::{HEADER, NOT_FOUND};
use career_lab::import::{NO_FILE, UNDECODABLE};
use serde_json::{Value, json};

use super::{Crew, anonymous, coded, done, fields, mark};
use crate::common::{Res, TestApp, adding_accounts, grant, multipart, request};

const H: &str = "dashboard/career-lab/hiring";
const ADMIN: usize = 0;
const ASSOC: usize = 1;
const STRANGER: usize = 2;

/// Gives the crew its Admin and Associate.
async fn staff(t: &TestApp, crew: &Crew) {
    grant(&t.pool, &crew.users[ADMIN], "Admins", true, true).await;
    grant(&t.pool, &crew.users[ASSOC], "Associate", true, true).await;
}

/// Uploads `data` as the field `name` of a CSV form.
async fn upload(t: &TestApp, tok: Option<&str>, name: &str, data: &[u8]) -> Res {
    let (content_type, body) = multipart(name, Some("hiring.csv"), "text/csv", data);
    let req = request("POST", &format!("{H}/csv/"), tok).header(header::CONTENT_TYPE, content_type);
    t.call(req.body(Body::from(body)).unwrap()).await
}

/// How many posts of organisation `org` exist.
async fn posts(t: &TestApp, org: &str) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM hiring WHERE organization = ?").bind(org).fetch_one(&t.pool).await.unwrap()
}

#[tokio::test]
async fn admins_and_associates_keep_the_hiring_posts() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "hir", 3).await;
    staff(&t, &crew).await;
    let org = mark("hir");
    let (admin, assoc, stranger) = (Some(crew.tok(ADMIN)), Some(crew.tok(ASSOC)), Some(crew.tok(STRANGER)));
    let list = format!("{H}/");

    anonymous(&t.get(&list, None).await);
    for (method, path) in [("GET", list.clone()), ("POST", list.clone()), ("GET", format!("{H}/csv/"))] {
        let res = t.json(method, &path, stranger, &json!({})).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{method} {path}: {}", res.json);
    }
    let res = t.json("POST", &list, assoc, &json!({})).await;
    let required = json!(["This field is required."]);
    fields(&res, json!({"role": required, "organization": required, "lastdate": required}));
    let bad = json!({"role": "Dev", "organization": org, "lastdate": "2030-01-31", "applylink": "ftp://jobs.example.com",
                     "jdlink": format!("https://a.io/{}", "a".repeat(200)), "vacancies": -1});
    fields(
        &t.json("POST", &list, assoc, &bad).await,
        json!({
            "applylink": ["Enter a valid URL."],
            "jdlink": ["Ensure this field has no more than 200 characters."],
            "vacancies": ["Ensure this value is greater than or equal to 0."],
        }),
    );

    let good = json!({"role": " Dev ", "organization": org, "lastdate": "2030-01-31", "posted_date": "2026-12-01",
                      "applylink": "https://jobs.example.com/a", "vacancies": 3});
    let res = t.json("POST", &list, assoc, &good).await;
    assert_eq!(res.general(), Some("Hiring posting created successfully."));
    let item = res.ok().clone();
    let id = item["id"].as_str().unwrap().to_owned();
    let keys: Vec<&String> = item.as_object().unwrap().keys().collect();
    assert_eq!(keys, HEADER);
    assert_eq!(
        (&item["role"], &item["posted_date"], &item["lastdate"], &item["vacancies"], &item["created_by"]),
        (&json!("Dev"), &json!("2026-12-01"), &json!("2030-01-31"), &json!(3), &json!("Throwaway"))
    );
    assert_eq!(t.get(&format!("{H}/{id}/"), admin).await.ok(), &item);
    coded(&t.get(&format!("{H}/missing/"), admin).await, 404, NOT_FOUND);

    let one = format!("{H}/{id}/");
    let res = t.json("PUT", &one, admin, &json!({"title": "Backend", "vacancies": 5})).await;
    assert_eq!(res.general(), Some("Hiring posting updated successfully."));
    assert_eq!(
        (&res.ok()["title"], &res.ok()["vacancies"], &res.ok()["role"]),
        (&json!("Backend"), &json!(5), &json!("Dev"))
    );
    fields(
        &t.json("PUT", &one, admin, &json!({"jdlink": "mailto:a@b.io"})).await,
        json!({"jdlink": ["Enter a valid URL."]}),
    );
    coded(&t.json("PUT", &format!("{H}/missing/"), admin, &json!({"role": ""})).await, 404, NOT_FOUND);
    assert_eq!(t.json("PUT", &one, stranger, &json!({})).await.status, StatusCode::FORBIDDEN);

    let past = json!({"role": "Ops", "organization": org, "lastdate": "2020-01-31"});
    assert_eq!(t.json("POST", &list, admin, &past).await.ok()["lastdate"], "2020-01-31");
    let count = |q: String| {
        let t = &t;
        async move { t.get(&format!("{H}/?{q}"), admin).await.ok()["pagination"]["count"].clone() }
    };
    assert_eq!(count(format!("organization={org}")).await, 2);
    assert_eq!(count(format!("search={org}&status=ongoing")).await, 1);
    assert_eq!(count(format!("organization={org}&status=previous")).await, 1);

    let res = t.get(&format!("{H}/csv/?organization={org}&status=ongoing"), assoc).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(res.headers[header::CONTENT_ENCODING], "gzip");
    let mut text = String::new();
    flate2::read::GzDecoder::new(&res.bytes[..]).read_to_string(&mut text).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert_eq!(lines[0], HEADER.join(","));
    assert!(lines[1].starts_with(&format!("{id},2026-12-01,Dev,{org},Backend,")), "{}", lines[1]);

    assert_eq!(t.json("DELETE", &one, stranger, &json!({})).await.status, StatusCode::FORBIDDEN);
    done(&t.json("DELETE", &one, assoc, &json!({})).await, "Hiring posting deleted successfully.");
    coded(&t.json("DELETE", &one, admin, &json!({})).await, 404, NOT_FOUND);
    assert_eq!(posts(&t, &org).await, 1);
    crew.drop(&t.pool).await;
}

#[tokio::test]
async fn imports_check_every_row_and_keep_the_good_ones() {
    let _accounts = adding_accounts().await;
    let Some(t) = TestApp::start().await else { return };
    let crew = Crew::new(&t.pool, "him", 3).await;
    staff(&t, &crew).await;
    let org = mark("him");
    let tok = Some(crew.tok(ASSOC));

    let csv = format!(
        "\u{feff}id,role,organization,lastdate,applylink,vacancies,created_by\r\n\
         x1,Dev,{org},2030-02-01,https://a.io/1,2,Asha\r\n\
         x2,Ops,,2030-02-01,ftp://a.io,two,Asha\r\n\
         \r\n\
         x3,\"Data, ML\",{org},2030-03-01,,,\r\n"
    );
    let res = upload(&t, tok, "file", csv.as_bytes()).await;
    assert_eq!(res.general(), Some("Imported 2 hiring posting(s)."), "{}", res.json);
    let errors = json!([{"row": 3, "errors": {
        "organization": ["This field may not be null."],
        "applylink": ["Enter a valid URL."],
        "vacancies": ["A valid integer is required."],
    }}]);
    assert_eq!(res.ok(), &json!({"created": 2, "errors": errors}));
    let rows: Vec<(String, Option<i64>, Option<String>, String)> = sqlx::query_as(
        "SELECT role, CAST(vacancies AS SIGNED), applylink, created_by_id FROM hiring WHERE organization = ? ORDER BY role",
    )
    .bind(&org)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let by = crew.id(ASSOC).to_owned();
    assert_eq!(
        rows,
        [
            ("Data, ML".to_owned(), None, None, by.clone()),
            ("Dev".to_owned(), Some(2), Some("https://a.io/1".to_owned()), by.clone()),
        ]
    );

    let res = upload(&t, Some(crew.tok(STRANGER)), "file", csv.as_bytes()).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.json);
    upload(&t, tok, "sheet", csv.as_bytes()).await.assert_bad(NO_FILE);
    upload(&t, tok, "file", &[0xff, 0xfe, 0x00, 0x41]).await.assert_bad(UNDECODABLE);
    let header = "role,organization,lastdate\n";
    let mut many = header.to_owned();
    for n in 0..2001 {
        writeln!(many, "Role {n},{org}-bulk,2030-01-01").unwrap();
    }
    upload(&t, tok, "file", many.as_bytes()).await.assert_bad("A file may hold at most 2000 rows.");
    assert_eq!(posts(&t, &format!("{org}-bulk")).await, 0);
    let cut = many.match_indices('\n').nth(2000).map_or(many.len(), |(i, _)| i + 1);
    let res = upload(&t, tok, "file", &many.as_bytes()[..cut]).await;
    assert_eq!(res.ok()["created"], 2000, "{}", res.json);
    assert_eq!(res.ok()["errors"], json!([]));
    assert_eq!(posts(&t, &format!("{org}-bulk")).await, 2000);

    let big = vec![b'a'; 2 * 1024 * 1024 + 1];
    upload(&t, tok, "file", &big).await.assert_bad("A file may hold at most 2 MiB.");
    let huge = vec![b'a'; 3 * 1024 * 1024];
    upload(&t, tok, "file", &huge).await.assert_bad("A file may hold at most 2 MiB.");
    let empty: Value = upload(&t, tok, "file", header.as_bytes()).await.ok().clone();
    assert_eq!(empty, json!({"created": 0, "errors": []}));
    crew.drop(&t.pool).await;
}
