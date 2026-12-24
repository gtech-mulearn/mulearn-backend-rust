//! `college-details/` and its file: the region's colleges with their level as text and their lead (a
//! member holding a verified, active Campus Lead link, the oldest first, then by name), the sort keys with
//! an id tiebreak, the search, and the file's bytes and record (W3-ZD-14).

use axum::http::StatusCode;
use campus::region::Kind;
use platform::permission::role::CAMPUS_LEAD;
use serde_json::{Value, json};

use super::{Link, World, csv_lines, exports};
use crate::common::TestApp;

/// `(id, title, code, level, lead)` of a college.
type Expected = (String, &'static str, &'static str, Option<&'static str>, Option<&'static str>);

/// Three colleges of a zone (two in its first district), with leads chosen by the rule, and organisations
/// the pages leave out.
struct Setup {
    w: World,
    zone: String,
    district: String,
    /// `(id, title, code, level, lead)` by id.
    rows: Vec<Expected>,
    zonal: (String, String),
    district_lead: (String, String),
}

async fn setup(t: &TestApp, tag: &'static str) -> Setup {
    let mut w = World::new(&t.pool, tag).await;
    let zone = w.zone("z", "W3ZD College Zone").await;
    let other = w.zone("o", "W3ZD Other Zone").await;
    let home = w.district("d1", "W3ZD College District", &zone).await;
    let next_door = w.district("d2", "W3ZD Next District", &zone).await;
    let far = w.district("d3", "W3ZD Far District", &other).await;
    let gamma = w.org("c1", "W3ZD Gamma College", "W3ZDCOG", "College", Some(&home)).await;
    let alpha = w.org("c2", "W3ZD Alpha College", "W3ZDCOA", "College", Some(&home)).await;
    let beta = w.org("c3", "W3ZD Beta College", "W3ZDCOB", "College", Some(&next_door)).await;
    w.college_level(&gamma, 3).await;
    w.college_level(&alpha, 1).await;
    w.org("k", "W3ZD Club", "W3ZDCOK", "Community", Some(&home)).await;
    let away = w.org("c4", "W3ZD Away College", "W3ZDCOX", "College", Some(&far)).await;
    let (zonal, zonal_tok) = w.lead(Kind::Zone, "W3ZD Zonal", &alpha).await;
    let (district_lead, district_tok) = w.lead(Kind::District, "W3ZD District", &alpha).await;
    // Gamma: the oldest held link beats a newer one, older pending, revoked and inactive ones, and an older
    // lead of another college. Alpha: two held links made at once, by name.
    let leads = [
        ("W3ZD Gamma Lead", &gamma, Link::Held, 10),
        ("W3ZD Gamma Newer", &gamma, Link::Held, 2),
        ("W3ZD Gamma Pending", &gamma, Link::Pending, 20),
        ("W3ZD Gamma Revoked", &gamma, Link::Revoked, 30),
        ("W3ZD Gamma Inactive", &gamma, Link::Inactive, 35),
        ("W3ZD Lead Beta", &alpha, Link::Held, 5),
        ("W3ZD Lead Alpha", &alpha, Link::Held, 5),
        ("W3ZD Beta Lead", &beta, Link::Held, 40),
        ("W3ZD Away Lead", &away, Link::Held, 60),
    ];
    for (name, org, state, days) in leads {
        let f = w.member(name, org).await;
        w.role(&f, CAMPUS_LEAD, state, w.ago(days)).await;
    }
    let gone = w.member("W3ZD Gone Lead", &gamma).await;
    w.role(&gone, CAMPUS_LEAD, Link::Held, w.ago(50)).await;
    w.suspend(&gone).await;
    let pending = w.person("W3ZD Unlinked Lead").await;
    w.link(&pending, &gamma, false, w.ago(1)).await;
    w.role(&pending, CAMPUS_LEAD, Link::Held, w.ago(70)).await;
    let rows = vec![
        (gamma, "W3ZD Gamma College", "W3ZDCOG", Some("3"), Some("W3ZD Gamma Lead")),
        (alpha, "W3ZD Alpha College", "W3ZDCOA", Some("1"), Some("W3ZD Lead Alpha")),
        (beta, "W3ZD Beta College", "W3ZDCOB", None, Some("W3ZD Beta Lead")),
    ];
    Setup {
        w,
        zone,
        district: home,
        rows,
        zonal: (zonal.id, zonal_tok),
        district_lead: (district_lead.id, district_tok),
    }
}

fn rows(picked: &[&Expected]) -> Value {
    let row = |(id, title, code, level, lead): &&Expected| json!({"id": id, "title": title, "code": code, "level": level, "lead": lead});
    Value::Array(picked.iter().map(row).collect())
}

#[tokio::test]
async fn the_list_shows_each_college_with_its_lead() {
    let Some(t) = TestApp::start().await else { return };
    let s = setup(&t, "col").await;
    let get = |query: &str| {
        let (t, tok, path) = (&t, &s.zonal.1, format!("dashboard/zonal/college-details/?{query}"));
        async move { t.get(&path, Some(tok)).await }
    };
    let [gamma, alpha, beta] = [&s.rows[0], &s.rows[1], &s.rows[2]];
    let data = |res: &crate::common::Res| res.ok()["data"].clone();

    let res = get("").await;
    assert_eq!(data(&res), rows(&[gamma, alpha, beta]), "by id");
    assert_eq!(
        res.ok()["pagination"],
        json!({"count": 3, "totalPages": 1, "isNext": false, "isPrev": false, "nextPage": null})
    );
    let keys: Vec<&String> = res.ok()["data"][0].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["id", "title", "code", "level", "lead"]);
    for (query, want) in [
        ("sortBy=title", [alpha, beta, gamma]),
        ("sortBy=-code", [gamma, beta, alpha]),
        ("sortBy=level", [beta, alpha, gamma]),
        ("sortBy=-level", [gamma, alpha, beta]),
        ("sortBy=lead", [gamma, alpha, beta]),
    ] {
        assert_eq!(data(&get(query).await), rows(&want), "{query}");
    }
    let page = get("perPage=2&pageIndex=2").await;
    assert_eq!(data(&page), rows(&[beta]));
    assert_eq!(page.ok()["pagination"]["isPrev"], true);
    assert_eq!(data(&get("search=beta").await), rows(&[beta]), "the title");
    assert_eq!(data(&get("search=w3zdcoa").await), rows(&[alpha]), "the code");

    let res = t.get("dashboard/district/college-details/", Some(&s.district_lead.1)).await;
    assert_eq!(data(&res), rows(&[gamma, alpha]), "the district's own colleges");
    s.w.finish().await;
}

#[tokio::test]
async fn the_file_holds_every_college_and_is_recorded() {
    let Some(t) = TestApp::start().await else { return };
    let s = setup(&t, "cof").await;
    let line = |(id, title, code, level, lead): &Expected| {
        [id.as_str(), title, code, level.unwrap_or(""), lead.unwrap_or("")].join(",")
    };
    for (kind, (lead, tok), file, region, n) in [
        (Kind::Zone, &s.zonal, "Zonal College Details.csv", json!({"zone": s.zone}), 3),
        (Kind::District, &s.district_lead, "District College Details.csv", json!({"district": s.district}), 2),
    ] {
        let res = t.get(&format!("dashboard/{}/college-details/csv/?search=beta", kind.segment()), Some(tok)).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(res.headers["content-disposition"], format!("attachment; filename=\"{file}\""));
        let mut want = vec!["id,title,code,level,lead".to_owned()];
        want.extend(s.rows[..n].iter().map(line));
        assert_eq!(csv_lines(&res), want);
        let mut record = region;
        record["rows"] = json!(n);
        record["entity_name"] = json!("organization");
        assert_eq!(exports(&t.pool, lead, &kind.route("college-details/csv/")).await, [record]);
    }
    s.w.finish().await;
}
