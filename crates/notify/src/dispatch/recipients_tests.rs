//! The plan each audience makes (the queries themselves run in the API
//! tests, `notify_feed::dispatch`).

use super::*;

fn event(kind: &str) -> Event {
    Event {
        organiser_type: Some(kind.into()),
        scope_org_id: Some("org".into()),
        organiser_ig_id: Some("ig".into()),
        organiser_org_id: Some("company".into()),
        organiser_ci_id: Some("chapter".into()),
    }
}

fn strs(args: &[Arg]) -> Vec<String> {
    args.iter()
        .map(|a| match a {
            Arg::Str(s) => s.clone(),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn query(r: Resolve<'_>) -> (Plan, Option<Target<'_>>) {
    match r {
        Resolve::Query(plan, target) => (plan, target),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_plan_keeps_active_users_and_leaves_the_actor_out() {
    let plan = Plan::linked("t", "l.x = ?", vec![s("v")]);
    let (sql, args) = plan.sql("DISTINCT u.id", None);
    assert_eq!(
        sql,
        "SELECT DISTINCT u.id FROM t l JOIN `user` u ON u.id = l.user_id WHERE l.x = ? AND COALESCE(u.suspended_at, u.suspended_by) IS NULL"
    );
    assert_eq!(strs(&args), ["v"]);
    let (sql, args) = plan.sql("COUNT(DISTINCT u.id)", Some("me"));
    assert!(
        sql.starts_with("SELECT COUNT(DISTINCT u.id) FROM t l") && sql.ends_with(" IS NULL AND u.id <> ?"),
        "{sql}"
    );
    assert_eq!(strs(&args), ["v", "me"]);
    let (sql, _) = Plan::everyone().sql("u.id", None);
    assert_eq!(sql, "SELECT u.id FROM `user` u WHERE 1 = 1 AND COALESCE(u.suspended_at, u.suspended_by) IS NULL");
}

#[test]
fn an_event_reaches_the_people_its_organiser_stands_for() {
    let campus = event("campus").plan();
    assert!(campus.from.starts_with("FROM user_organization_link l") && campus.from.ends_with(CAMPUS));
    assert_eq!(strs(&campus.args), ["org"]);
    let ig = event("global_ig").plan();
    assert!(ig.from.starts_with("FROM user_ig_link l") && ig.from.ends_with(IG));
    assert_eq!(strs(&ig.args), ["ig"]);
    let chapter = event("campus_ig").plan();
    assert!(chapter.from.contains("NOT EXISTS (SELECT 1 FROM user_ig_link a WHERE a.ig_id = ?"));
    assert_eq!(strs(&chapter.args), ["org", "ig", "ig"]);
    let no_ig = Event { organiser_ig_id: None, ..event("campus_ig") }.plan();
    assert_eq!((no_ig.from.ends_with(CAMPUS), strs(&no_ig.args)), (true, vec!["org".to_owned()]));
    let company = event("company").plan();
    assert_eq!((company.from.ends_with(CAMPUS), strs(&company.args)), (true, vec!["company".to_owned()]));
    for other in ["admin", "partner", ""] {
        assert_eq!(event(other).plan(), Plan::everyone(), "{other}");
    }
    assert_eq!(Event::default().plan(), Plan::everyone());
    let blank = Event { organiser_type: Some("campus".into()), ..Event::default() }.plan();
    assert_eq!(strs(&blank.args), [""], "a missing organisation matches nobody");
}

#[test]
fn an_event_broadcasts_to_its_organisers_audience() {
    assert_eq!(event("campus").target(), Some(Target::Campus("org")));
    assert_eq!(event("global_ig").target(), Some(Target::InterestGroup("ig")));
    assert_eq!(event("campus_ig").target(), Some(Target::CampusIg("chapter")));
    for everyone in ["admin", "partner", ""] {
        assert_eq!(event(everyone).target(), Some(Target::Global), "{everyone}");
    }
    assert_eq!(Event::default().target(), Some(Target::Global));
    assert_eq!(event("company").target(), None);
    assert_eq!(Event { scope_org_id: None, ..event("campus") }.target(), None);
    assert_eq!(Event { organiser_ig_id: None, ..event("global_ig") }.target(), None);
    assert_eq!(Event { organiser_ci_id: None, ..event("campus_ig") }.target(), None);
}

#[test]
fn audiences_resolve_to_ids_or_plans() {
    assert_eq!(Audience::User("a").resolve(None), Resolve::Ids(vec!["a"]));
    assert_eq!(Audience::Users(vec!["a", "b"]).resolve(None), Resolve::Ids(vec!["a", "b"]));
    let (admins, target) = query(Audience::Admins.resolve(None));
    assert!(admins.from.contains("r.title = ?") && admins.from.contains("l.verified = 1 AND l.is_active = 1"));
    assert_eq!((strs(&admins.args), target), (vec!["Admins".to_owned()], None));
    let (members, target) = query(Audience::CircleMembers("c").resolve(None));
    assert!(members.from.ends_with("l.circle_id = ? AND l.accepted = 1") && target.is_none());
    let (leads, _) = query(Audience::CircleLeads("c").resolve(None));
    assert!(leads.from.ends_with("l.circle_id = ? AND l.lead = 1 AND l.accepted = 1"));
    assert_eq!(strs(&leads.args), ["c"]);
    let (interested, target) = query(Audience::EventInterested("e").resolve(None));
    assert!(interested.from.starts_with("FROM events_interest l"));
    assert_eq!((strs(&interested.args), target), (vec!["e".to_owned()], Some(Target::EventInterest("e"))));
    assert_eq!(query(Audience::Everyone.resolve(None)), (Plan::everyone(), Some(Target::Global)));
    let (media, target) = query(Audience::MediaIgLinks(vec!["m1", "m2"]).resolve(None));
    assert!(media.from.contains("m.id IN (?, ?)") && media.from.contains("l.assignment_type = 'LEARNER'"));
    assert_eq!((strs(&media.args), target), (vec!["m1".to_owned(), "m2".to_owned()], None));
    assert_eq!(Audience::MediaIgLinks(vec![]).resolve(None), Resolve::Nobody);
}

#[test]
fn an_event_audience_needs_its_event() {
    let scope = Audience::EventScope("e");
    assert_eq!(scope.event_id(), Some("e"));
    assert_eq!(scope.resolve(None), Resolve::Nobody);
    let row = event("admin");
    assert_eq!(query(scope.resolve(Some(&row))), (Plan::everyone(), Some(Target::Global)));
    assert_eq!(Audience::EventInterested("e").event_id(), None, "interest needs no event row");
}
