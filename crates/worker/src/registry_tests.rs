//! Unit tests of [`super`]: argument binding as Python binds a call, retry
//! policies, errors, and the start check.

use serde::Deserialize;
use serde_json::json;

use super::*;
use crate::schedule::Every;
use crate::test_jobs::{Echo, Flaky, Log, Single, Sleep, Tick};

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Poster {
    record_id: u64,
    url: String,
    #[serde(default = "posters")]
    subdir: String,
}

fn posters() -> String {
    "posters".into()
}

const PARAMS: &[&str] = &["record_id", "url", "subdir"];

fn kw(pairs: &[(&str, Value)]) -> Map<String, Value> {
    pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
}

#[test]
fn positional_then_keyword_arguments_bind_by_name() {
    let p: Poster = bind(PARAMS, vec![json!(1), json!("u")], Map::new()).unwrap();
    assert_eq!(p, Poster { record_id: 1, url: "u".into(), subdir: "posters".into() }, "defaults fill the rest");
    let p: Poster = bind(PARAMS, vec![json!(1)], kw(&[("url", json!("u")), ("subdir", json!("s"))])).unwrap();
    assert_eq!(p, Poster { record_id: 1, url: "u".into(), subdir: "s".into() });
    let p: Poster = bind(PARAMS, vec![], kw(&[("url", json!("u")), ("record_id", json!(2))])).unwrap();
    assert_eq!(p.record_id, 2);
}

#[test]
fn anything_else_is_refused() {
    let too_many = bind::<Poster>(PARAMS, vec![json!(1), json!("u"), json!("s"), json!("x")], Map::new());
    assert_eq!(too_many.unwrap_err(), ArgsRefused::TooMany);
    let unknown = bind::<Poster>(PARAMS, vec![json!(1), json!("u")], kw(&[("field", json!("is_admin"))]));
    assert_eq!(unknown.unwrap_err(), ArgsRefused::Unknown);
    let twice = bind::<Poster>(PARAMS, vec![json!(1), json!("u")], kw(&[("url", json!("v"))]));
    assert_eq!(twice.unwrap_err(), ArgsRefused::Twice);
    for args in [vec![json!("1"), json!("u")], vec![json!(-1), json!("u")], vec![json!(1)], vec![json!(1), json!(null)]]
    {
        assert_eq!(bind::<Poster>(PARAMS, args.clone(), Map::new()).unwrap_err(), ArgsRefused::Shape, "{args:?}");
    }
    assert_eq!(bind::<NoArgs>(&[], vec![json!(1)], Map::new()).unwrap_err(), ArgsRefused::TooMany);
    assert!(bind::<NoArgs>(&[], vec![], Map::new()).is_ok());
}

#[test]
fn refusals_never_quote_a_value() {
    let refused = bind::<Poster>(PARAMS, vec![json!("secret-token"), json!("u")], Map::new()).unwrap_err();
    assert_eq!(refused.to_string(), "arguments of the wrong shape");
    for r in [ArgsRefused::TooMany, ArgsRefused::Unknown, ArgsRefused::Twice] {
        assert!(!r.to_string().contains("secret"));
    }
}

#[test]
fn retry_policies() {
    let r = Retry::times(2, Duration::from_millis(100));
    assert_eq!((r.after(0), r.after(1), r.after(2)), (Some(r.delay), Some(r.delay), None));
    assert_eq!(Retry::NEVER, Retry::times(0, Duration::ZERO));
}

#[test]
fn errors_say_whether_to_retry() {
    let e: JobError = sqlx::Error::PoolTimedOut.into();
    assert!(e.retryable(), "a database error is worth another attempt");
    assert!(JobError::retry(anyhow::anyhow!("x")).retryable());
    let fatal = JobError::fail(anyhow::anyhow!("inner").context("outer"));
    assert!(!fatal.retryable());
    assert_eq!(fatal.to_string(), "outer: inner", "the whole chain is logged");
}

#[test]
fn names_are_served_once_each() {
    let log = Log::default();
    let mut r = Registry::default();
    r.add(Sleep(log.clone())).unwrap().add(Echo(log.clone())).unwrap();
    assert_eq!(r.names(), vec!["worker_test.echo", "worker_test.sleep"], "sorted");
    let err = r.add(Echo(log)).err().unwrap();
    assert_eq!(err.to_string(), "task worker_test.echo registered twice");
    let (name, job) = r.get("worker_test.sleep").unwrap();
    assert_eq!(
        (name, job.deadline(), job.retry(), job.exclusive()),
        (Sleep::NAME, Sleep::DEADLINE, Retry::NEVER, false)
    );
    assert!(r.get("worker_test.nobody").is_none());
    assert!(r.get("worker_test.Echo").is_none(), "names match exactly");
}

#[test]
fn the_start_check_refuses_a_schedule_it_cannot_run() {
    let log = Log::default();
    let mut r = Registry::default();
    r.add(Tick).unwrap().add(Echo(log.clone())).unwrap().add(Flaky::new(&log, 0, false)).unwrap();
    r.add(Single(log)).unwrap();
    let tick = Entry { job: Tick::NAME, every: Every::Minutes(15) };
    r.check(&[tick, Entry { job: Single::NAME, every: Every::Daily { hour: 0, minute: 5 } }]).unwrap();
    r.check(&[]).unwrap();
    let cases = [
        (
            vec![Entry { job: "worker_test.nobody", every: Every::Minutes(1) }],
            "scheduled task worker_test.nobody is not registered",
        ),
        (vec![Entry { job: Echo::NAME, every: Every::Minutes(1) }], "scheduled task worker_test.echo needs arguments"),
        (
            vec![Entry { job: Tick::NAME, every: Every::Minutes(7) }],
            "scheduled task worker_test.tick: bad timing Minutes(7)",
        ),
        (
            vec![tick, Entry { job: Tick::NAME, every: Every::Hourly { minute: 5 } }],
            "task worker_test.tick scheduled twice",
        ),
    ];
    for (schedule, message) in cases {
        assert_eq!(r.check(&schedule).unwrap_err().to_string(), message);
    }
}

#[test]
fn exclusive_jobs_say_so() {
    let mut r = Registry::default();
    r.add(Single(Log::default())).unwrap().add(Tick).unwrap();
    assert!(r.get(Single::NAME).unwrap().1.exclusive());
    assert!(!r.get(Tick::NAME).unwrap().1.exclusive());
    assert!(r.get(Tick::NAME).unwrap().1.takes_no_args());
}
