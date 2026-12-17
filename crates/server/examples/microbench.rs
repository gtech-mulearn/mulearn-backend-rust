//! Function-level benchmarks of the Rust ports, matching `tools/microbench.py run` case by case.
//!
//! ```text
//! cargo run --release -p server --example microbench -- ~/.cache/mulearn-rs/microbench_data.json \
//!     > bench/results/micro_rs.json
//! ```
//!
//! Reads the data file written by `tools/microbench.py prepare` (the 50k-row student board, college
//! links, a token, a password hash, form values) and times each case the way the Python side does:
//! calibrated batches (about 50 ms, 500 ms for the heavy cases), 11 batches (5 for the password),
//! median time per call. Prints one JSON object on stdout.

use std::collections::HashSet;
use std::hint::black_box;
use std::time::{Duration, Instant};

use chrono::Utc;
use leaderboard::boards::students_page;
use leaderboard::repo::StudentRow;
use leaderboard::snapshot::{Institutions, Snapshot, StudentBoard};
use platform::form::{CharSpec, boolean_field, char_field, date_field, email_ok, uuid_field};
use platform::media::MediaStore;
use platform::pagination::{PageQuery, page_window};
use platform::token::TokenVerifier;
use platform::{envelope, password, search};
use serde_json::{Map, Value, json};

/// Median and minimum nanoseconds per call over the batches.
fn stats(per_call: &mut [f64], iters: u32, batches: usize) -> Value {
    per_call.sort_by(f64::total_cmp);
    json!({
        "ns_per_call": (per_call[per_call.len() / 2] * 10.0).round() / 10.0,
        "min_ns": (per_call[0] * 10.0).round() / 10.0,
        "iters": iters,
        "batches": batches,
    })
}

/// Iterations that fill about `budget` for a call that took `one`.
fn calibrate(one: Duration, budget: Duration) -> u32 {
    let n = budget.as_secs_f64() / one.as_secs_f64().max(1e-9);
    if n >= f64::from(u32::MAX) { u32::MAX } else { (n as u32).max(1) }
}

/// Times `f` in calibrated batches; returns per-call statistics.
fn timed<R>(budget: Duration, batches: usize, mut f: impl FnMut() -> R) -> Value {
    black_box(f());
    let t = Instant::now();
    black_box(f());
    let iters = calibrate(t.elapsed(), budget);
    let mut per_call = Vec::with_capacity(batches);
    for _ in 0..batches {
        let t = Instant::now();
        for _ in 0..iters {
            black_box(f());
        }
        per_call.push(t.elapsed().as_secs_f64() * 1e9 / f64::from(iters));
    }
    stats(&mut per_call, iters, batches)
}

/// Like [`timed`], but each call consumes a fresh input built outside the timed region.
fn timed_with_input<I, R>(
    budget: Duration,
    batches: usize,
    mut make: impl FnMut() -> I,
    mut f: impl FnMut(I) -> R,
) -> Value {
    black_box(f(make()));
    let input = make();
    let t = Instant::now();
    black_box(f(input));
    let iters = calibrate(t.elapsed(), budget);
    let mut per_call = Vec::with_capacity(batches);
    for _ in 0..batches {
        let inputs: Vec<I> = (0..iters).map(|_| make()).collect();
        let t = Instant::now();
        for input in inputs {
            black_box(f(input));
        }
        per_call.push(t.elapsed().as_secs_f64() * 1e9 / f64::from(iters));
    }
    stats(&mut per_call, iters, batches)
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// Same checks as the Python case: char, email, choice, date, uuid, bool.
fn validate_form(form: &Value) -> Result<usize, String> {
    let name = char_field(&form["full_name"], &CharSpec::text(150))?;
    let email = char_field(&form["email"], &CharSpec::text(200))?
        .filter(|e| email_ok(e))
        .ok_or("Enter a valid email address.")?;
    let gender = text(form, "gender");
    if !["Male", "Female", "Others"].contains(&gender) {
        return Err(format!("\"{gender}\" is not a valid choice."));
    }
    let dob = date_field(&form["dob"])?;
    let id = uuid_field(&form["uuid"])?;
    let public = boolean_field(&form["is_public"], false)?;
    Ok(name.map_or(0, |n| n.len())
        + email.len()
        + usize::from(dob.is_some())
        + id.len()
        + usize::from(public == Some(true)))
}

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).ok_or_else(|| anyhow::anyhow!("usage: microbench DATA_JSON"))?;
    let data: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let rows: Vec<StudentRow> = data["rows"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|r| StudentRow {
                    id: r[0].as_str().unwrap_or_default().to_owned(),
                    muid: r[1].as_str().unwrap_or_default().to_owned(),
                    full_name: r[2].as_str().unwrap_or_default().to_owned(),
                    total_karma: r[3].as_i64().unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();
    let firsts: Vec<(String, String)> = data["firsts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| (r[0].as_str().unwrap_or_default().to_owned(), r[1].as_str().unwrap_or_default().to_owned()))
        .collect();
    let pictures: HashSet<Box<str>> = HashSet::new();
    let institutions = Institutions::build(firsts.clone());
    let board = StudentBoard::build(rows.clone(), &institutions, &pictures);
    let snap = Snapshot { students: board, institutions: Institutions::build(firsts), ..Snapshot::default() };
    let media = MediaStore::new(std::env::temp_dir(), "http://127.0.0.1");
    let top20: Vec<Value> = (0..snap.students.len().min(20))
        .map(|i| {
            json!({
                "full_name": &*snap.students.names[i],
                "muid": &*snap.students.muids[i],
                "total_karma": snap.students.karma[i],
                "institution": snap.institution(snap.students.institution[i]),
                "profile_pic": Value::Null,
            })
        })
        .collect();
    let verifier = TokenVerifier::new(text(&data, "key").as_bytes());
    let header = format!("Bearer {}", text(&data, "token"));
    let (pass, encoded) = (text(&data, "password"), text(&data, "encoded"));
    let terms: Vec<String> = data["terms"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(|s| format!("search={s}&perPage=20")))
        .collect();
    let rank_users: Vec<&str> = data["rank_users"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let names: Vec<&str> = rows.iter().take(1000).map(|r| r.full_name.as_str()).collect();
    let form = &data["form"];

    let fast = Duration::from_millis(50);
    let heavy = Duration::from_millis(500);
    let mut cases = Map::new();
    let mut put = |name: &str, v: Value| {
        eprintln!("{name:<16} {:>16} ns/call", v["ns_per_call"]);
        cases.insert(name.to_owned(), v);
    };
    put("token_verify", timed(fast, 11, || verifier.verify_header(Some(header.as_bytes()), Utc::now()).is_ok()));
    put("password_check", timed(heavy, 5, || password::check(pass, encoded)));
    put("form_validate", timed(fast, 11, || validate_form(form)));
    put("page_window", timed(fast, 11, || page_window(rows.len(), &PageQuery::parse(Some("pageIndex=37&perPage=20")))));
    put("search_fold", timed(fast, 11, || names.iter().map(|n| search::fold(n)).collect::<Vec<_>>()));
    put(
        "board_build",
        timed_with_input(heavy, 11, || rows.clone(), |r| StudentBoard::build(r, &snap.institutions, &pictures).len()),
    );
    put(
        "board_page",
        timed(heavy, 11, || {
            students_page(&snap, &snap.students, &PageQuery::parse(Some("pageIndex=37&perPage=20")), &media).data.len()
        }),
    );
    let mut t = 0;
    put(
        "board_search",
        timed(heavy, 11, || {
            t = (t + 1) % terms.len();
            students_page(&snap, &snap.students, &PageQuery::parse(Some(&terms[t])), &media).data.len()
        }),
    );
    put("envelope_top20", timed(fast, 11, || envelope::success_bytes(&top20).map(|b| b.len())));
    let mut u = 0;
    put(
        "profile_rank",
        timed(fast, 11, || {
            u = (u + 1) % rank_users.len();
            snap.students.rank_of(rank_users[u])
        }),
    );
    let out = json!({"side": "rust", "rows": rows.len(), "at": Utc::now().to_rfc3339(), "cases": cases});
    println!("{}", serde_json::to_string_pretty(&out)?);
    Ok(())
}
