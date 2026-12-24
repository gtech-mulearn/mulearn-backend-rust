//! `student-details/` and its file: members only, with shared ranks for equal wallets, Django's sort keys
//! plus an id tiebreak, the search, paging, the file's bytes and record (W3-ZD-14), and the export limit
//! (W3-ZD-13).

use axum::http::StatusCode;
use campus::region::{EXPORTS, Kind};
use serde_json::{Value, json};

use super::{World, csv_lines, exports};
use crate::common::{Fixture, TestApp};

/// One member as the test expects them.
#[derive(Clone)]
struct Row {
    who: Fixture,
    name: &'static str,
    karma: Option<i64>,
    level: Option<String>,
    /// The level's `level_order`; 0 without a level.
    order: i64,
    /// Rank in the zone, then in the district.
    ranks: (Option<u64>, Option<u64>),
    in_district: bool,
}

impl Row {
    fn json(&self, kind: Kind) -> Value {
        let rank = if kind == Kind::Zone { self.ranks.0 } else { self.ranks.1 };
        json!({"full_name": self.name, "muid": self.who.muid, "karma": self.karma, "rank": rank, "level": self.level})
    }

    fn line(&self, kind: Kind) -> String {
        let v = self.json(kind);
        let cell = |k: &str| match &v[k] {
            Value::Null => String::new(),
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        ["full_name", "muid", "karma", "rank", "level"].map(cell).join(",")
    }
}

/// A zone of two districts with seven members (five in the first district) and four people who are not.
struct Setup {
    w: World,
    zone: String,
    district: String,
    rows: Vec<Row>,
    zonal: (Fixture, String),
    district_lead: (Fixture, String),
}

async fn setup(t: &TestApp, tag: &'static str) -> Setup {
    let mut w = World::new(&t.pool, tag).await;
    let zone = w.zone("z", "W3ZD Student Zone").await;
    let other = w.zone("o", "W3ZD Other Zone").await;
    let home = w.district("d1", "W3ZD Student District", &zone).await;
    let next_door = w.district("d2", "W3ZD Next District", &zone).await;
    let far = w.district("d3", "W3ZD Far District", &other).await;
    let c1 = w.college("c1", &format!("W3ZD{tag}1"), &home).await;
    let c2 = w.college("c2", &format!("W3ZD{tag}2"), &next_door).await;
    let c3 = w.college("c3", &format!("W3ZD{tag}3"), &far).await;
    let club = w.org("k", "W3ZD Club", &format!("W3ZD{tag}K"), "Community", Some(&home)).await;
    let zonal = w.lead(Kind::Zone, "W3ZD Lead", &c1).await;
    let district_lead = w.lead(Kind::District, "W3ZD Manager", &c1).await;
    let level = |order: i32| {
        let pool = t.pool.clone();
        async move {
            let name: String = sqlx::query_scalar("SELECT name FROM level WHERE level_order = ? ORDER BY id LIMIT 1")
                .bind(order)
                .fetch_one(&pool)
                .await
                .unwrap();
            name
        }
    };
    let mut rows = vec![
        Row {
            who: zonal.0.clone(),
            name: "W3ZD Lead",
            karma: None,
            level: None,
            order: 0,
            ranks: (None, None),
            in_district: true,
        },
        Row {
            who: district_lead.0.clone(),
            name: "W3ZD Manager",
            karma: None,
            level: None,
            order: 0,
            ranks: (None, None),
            in_district: true,
        },
    ];
    // B and C have equal wallets and share a rank; E has B's karma, updated earlier, so is behind both.
    let students = [
        ("W3ZD Anu", &c1, 900, 1, 2, (1, 1)),
        ("W3ZD Bala", &c1, 500, 2, 1, (2, 2)),
        ("W3ZD Chitra", &c1, 500, 2, 1, (2, 2)),
        ("W3ZD Eapen", &c2, 500, 3, 1, (4, 0)),
        ("W3ZD Fathima", &c2, 100, 1, 3, (5, 0)),
    ];
    for (name, org, karma, updated, order, (zone_rank, district_rank)) in students {
        let who = w.member(name, org).await;
        w.wallet_at(&who, karma, w.ago(updated), w.ago(100)).await;
        w.at_level(&who, order).await;
        let in_district = org == &c1;
        let ranks = (Some(zone_rank), in_district.then_some(district_rank));
        let level = Some(level(order).await);
        rows.push(Row { who, name, karma: Some(karma), level, order: i64::from(order), ranks, in_district });
    }
    for (name, org, verified) in
        [("W3ZD Pending", &c1, false), ("W3ZD Away", &c3, true), ("W3ZD Fan", &club, true), ("W3ZD Gone", &c1, true)]
    {
        let f = w.person(name).await;
        w.link(&f, org, verified, w.ago(3)).await;
        w.wallet(&f, 10_000).await;
        if name == "W3ZD Gone" {
            w.suspend(&f).await;
        }
    }
    rows.sort_by(|a, b| a.who.id.cmp(&b.who.id));
    Setup { w, zone, district: home, rows, zonal, district_lead }
}

fn data(res: &crate::common::Res) -> Value {
    res.ok()["data"].clone()
}

fn rows(kind: Kind, rows: &[&Row]) -> Value {
    Value::Array(rows.iter().map(|r| r.json(kind)).collect())
}

#[tokio::test]
async fn the_list_pages_sorts_and_searches_members() {
    let Some(t) = TestApp::start().await else { return };
    let s = setup(&t, "STL").await;
    let tok = &s.zonal.1;
    let get = |query: &str| {
        let (t, path) = (&t, format!("dashboard/zonal/student-details/?{query}"));
        async move { t.get(&path, Some(tok)).await }
    };
    let by_id: Vec<&Row> = s.rows.iter().collect();

    let res = get("perPage=100").await;
    assert_eq!(data(&res), rows(Kind::Zone, &by_id), "the default order is the id");
    let first = get("perPage=3").await;
    assert_eq!(data(&first), rows(Kind::Zone, &by_id[..3]));
    assert_eq!(
        first.ok()["pagination"],
        json!({"count": 7, "totalPages": 3, "isNext": true, "isPrev": false, "nextPage": 2})
    );
    let last = get("perPage=3&pageIndex=3").await;
    assert_eq!(data(&last), rows(Kind::Zone, &by_id[6..]));
    assert_eq!(last.ok()["pagination"]["nextPage"], Value::Null);

    let sorted = |key: fn(&Row) -> (i64, String)| {
        let mut v = by_id.clone();
        v.sort_by_key(|r| key(r));
        v
    };
    let karma_desc = sorted(|r| (r.karma.map_or(i64::MAX, |k| -k), r.who.id.clone()));
    assert_eq!(data(&get("perPage=100&sortBy=-karma").await), rows(Kind::Zone, &karma_desc), "nulls last");
    let level = sorted(|r| (r.order, r.who.id.clone()));
    assert_eq!(data(&get("perPage=100&sortBy=level").await), rows(Kind::Zone, &level), "by level order, nulls first");
    let names = sorted(|r| (0, r.name.to_owned()));
    assert_eq!(data(&get("perPage=100&sortBy=full_name").await), rows(Kind::Zone, &names));
    let names_desc: Vec<&Row> = names.iter().rev().copied().collect();
    assert_eq!(data(&get("perPage=100&sortBy=-full_name").await), rows(Kind::Zone, &names_desc));
    let muids = sorted(|r| (0, r.who.muid.clone()));
    assert_eq!(data(&get("perPage=100&sortBy=muid").await), rows(Kind::Zone, &muids));
    assert_eq!(data(&get("perPage=100&sortBy=rank").await), rows(Kind::Zone, &by_id), "unknown key: the default");

    let bala: Vec<&Row> = by_id.iter().copied().filter(|r| r.name == "W3ZD Bala").collect();
    let res = get("search=bala").await;
    assert_eq!((data(&res), &res.ok()["pagination"]["count"]), (rows(Kind::Zone, &bala), &json!(1)));
    let third: Vec<&Row> = by_id.iter().copied().filter(|r| r.name == "W3ZD Fathima").collect();
    let level_three = by_id.iter().find(|r| r.name == "W3ZD Fathima").unwrap().level.clone().unwrap();
    let res = get(&format!("search={}", crate::common::form_encode(&level_three))).await;
    assert_eq!((data(&res), &res.ok()["pagination"]["count"]), (rows(Kind::Zone, &third), &json!(1)));
    s.w.finish().await;
}

#[tokio::test]
async fn a_district_ranks_its_own_members() {
    let Some(t) = TestApp::start().await else { return };
    let s = setup(&t, "STD").await;
    let mine: Vec<&Row> = s.rows.iter().filter(|r| r.in_district).collect();
    let res = t.get("dashboard/district/student-details/?perPage=100", Some(&s.district_lead.1)).await;
    assert_eq!(data(&res), rows(Kind::District, &mine));
    assert_eq!(res.ok()["pagination"]["count"], 5);
    s.w.finish().await;
}

#[tokio::test]
async fn the_file_holds_every_member_ranked_as_the_list_and_is_recorded() {
    let Some(t) = TestApp::start().await else { return };
    let s = setup(&t, "STC").await;
    for (kind, (lead, tok), file, region) in [
        (Kind::Zone, &s.zonal, "Zonal Student Details.csv", json!({"zone": s.zone})),
        (Kind::District, &s.district_lead, "District Student Details.csv", json!({"district": s.district})),
    ] {
        let mine: Vec<&Row> = s.rows.iter().filter(|r| kind == Kind::Zone || r.in_district).collect();
        let res = t
            .get(&format!("dashboard/{}/student-details/csv/?search=bala&sortBy=-karma", kind.segment()), Some(tok))
            .await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(res.headers["content-disposition"], format!("attachment; filename=\"{file}\""));
        let mut want = vec!["full_name,muid,karma,rank,level".to_owned()];
        want.extend(mine.iter().map(|r| r.line(kind)));
        assert_eq!(csv_lines(&res), want, "every member by id; the search and sort are ignored, as in Django");
        let list = t.get(&format!("dashboard/{}/student-details/?perPage=100", kind.segment()), Some(tok)).await;
        let listed: Vec<Value> = data(&list).as_array().unwrap().iter().map(|r| r["rank"].clone()).collect();
        let filed: Vec<Value> = mine.iter().map(|r| r.json(kind)["rank"].clone()).collect();
        assert_eq!(listed, filed, "the file and the list rank alike");
        let mut record = region.clone();
        record["rows"] = json!(mine.len());
        record["entity_name"] = json!("user");
        assert_eq!(exports(&t.pool, &lead.id, &kind.route("student-details/csv/")).await, [record]);
    }
    s.w.finish().await;
}

#[tokio::test]
async fn exports_are_limited_per_user_across_the_files() {
    let Some(t) = TestApp::start().await else { return };
    let mut w = World::new(&t.pool, "thr").await;
    let zone = w.zone("z", "W3ZD Busy Zone").await;
    let district = w.district("d", "W3ZD Busy District", &zone).await;
    let college = w.college("c", "W3ZDTHR", &district).await;
    let (lead, tok) = w.lead(Kind::Zone, "W3ZD Busy", &college).await;
    let routes = ["dashboard/zonal/student-details/csv/", "dashboard/zonal/college-details/csv/"];
    for i in 0..EXPORTS.limit {
        let res = t.get(routes[i as usize % 2], Some(&tok)).await;
        assert_eq!(res.status, StatusCode::OK, "download {i}");
    }
    for route in routes {
        let res = t.get(route, Some(&tok)).await;
        assert_eq!((res.status, &res.json["statusCode"]), (StatusCode::TOO_MANY_REQUESTS, &json!(429)), "{route}");
    }
    let students = exports(&t.pool, &lead.id, "zonal/student-details/csv/").await.len();
    let colleges = exports(&t.pool, &lead.id, "zonal/college-details/csv/").await.len();
    assert_eq!(students + colleges, EXPORTS.limit as usize, "a refused download is not recorded");
    w.finish().await;
}
