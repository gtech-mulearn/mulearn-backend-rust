//! Unit tests for [`super`]: keys, kinds, the code's grants and the plan.

use super::*;
use crate::capability::kind;

fn s(v: &str) -> String {
    v.to_owned()
}

fn row(id: &str, title: &str) -> RoleRow {
    RoleRow { id: s(id), title: s(title), key: None }
}

fn world() -> Inputs {
    Inputs {
        roles: vec![
            row("admins", "Admins"),
            row("campus", "Campus Lead"),
            row("zonal", "Zonal Campus Lead"),
            row("lead-ai", "AI IGLead"),
            row("lead-web", "WEB CampusIGLead"),
            row("webdev", "Web Development"),
            row("reports", "Reports Team"),
            row("student", "Student"),
        ],
        dynamic_roles: vec![(s(kind::LC_REPORTS), s("reports")), (s(kind::KARMA_VOUCHER), s("webdev"))],
        dynamic_users: vec![(s(kind::LC_REPORTS), s("user-1")), (s(kind::HACKATHON), s("user-2"))],
        unscoped_links: vec![(s("link-1"), s("lead-ai")), (s("link-2"), s("lead-web")), (s("link-3"), s("campus"))],
        igs: vec![(s("ig-ai"), s("AI")), (s("ig-web"), s("WEB")), (s("ig-other"), s("ai"))],
    }
}

#[test]
fn the_code_grants_follow_each_titles_kind() {
    let w = world();
    let grants = code_grants(&w.roles, &w.dynamic_roles, &w.dynamic_users);
    let rule = |role: &str, p: Permission| grants.roles.get(&(s(role), p)).copied();
    for p in Permission::ALL.iter().filter(|p| p.rule().grant.everywhere.contains(&role::ADMINS)) {
        assert_eq!(rule("admins", *p), Some(ScopeRule::Everywhere), "{}", p.name());
    }
    assert_eq!(rule("admins", Permission::MentorWorkspace), None, "only what the table gives");
    assert_eq!(rule("campus", Permission::CampusRead), Some(ScopeRule::OwnCampus));
    assert_eq!(rule("zonal", Permission::ZonalDashboard), Some(ScopeRule::OwnZone));
    assert_eq!(rule("lead-ai", Permission::IgEdit), Some(ScopeRule::Assigned));
    assert_eq!(rule("lead-web", Permission::IgEdit), None, "campus group leads are not per-group leads");
    assert_eq!(rule("reports", Permission::AccountLookup), Some(ScopeRule::Everywhere), "through LC Reports");
    assert_eq!(rule("student", Permission::AccountLookup), None);
    assert_eq!(grants.users.get(&(s("user-1"), Permission::AccountLookup)).map(String::as_str), Some(kind::LC_REPORTS));
    assert_eq!(grants.users.len(), 1, "only the LC Reports holder");
}

#[test]
fn capability_rows_no_rule_reads_grant_nothing_and_are_counted() {
    let w = world();
    let grants = code_grants(&w.roles, &w.dynamic_roles, &w.dynamic_users);
    assert!(!grants.roles.keys().any(|(id, _)| id == "webdev"));
    assert_eq!(grants.unread, BTreeMap::from([(s(kind::HACKATHON), 1), (s(kind::KARMA_VOUCHER), 1)]));
}

#[test]
fn titles_without_a_role_are_reported_and_titles_match_exactly() {
    let roles = [row("a", "admins"), row("c", "Campus Lead")];
    let grants = code_grants(&roles, &[], &[]);
    assert!(grants.missing_titles.contains(role::ADMINS), "\"admins\" is not Admins");
    assert!(!grants.roles.keys().any(|(id, _)| id == "a"));
    assert!(!grants.missing_titles.contains(role::CAMPUS_LEAD));
}

#[test]
fn a_title_grant_keeps_its_rule_when_a_capability_also_grants() {
    let roles = [row("admins", "Admins")];
    let grants = code_grants(&roles, &[(s(kind::LC_REPORTS), s("admins"))], &[]);
    assert_eq!(grants.roles.get(&(s("admins"), Permission::AccountLookup)), Some(&ScopeRule::Everywhere));
    assert_eq!(grants.roles.keys().filter(|(_, p)| *p == Permission::AccountLookup).count(), 1);
}

#[test]
fn the_plan_fills_kinds_scopes_and_locks() {
    let seed = plan(&world());
    let fill = |id: &str| seed.roles.iter().find(|r| r.id == id).cloned().unwrap();
    let admins = fill("admins");
    assert_eq!(
        (admins.key.as_str(), admins.kind, admins.scope, admins.locked),
        ("admins", RoleKind::System, ScopeKind::None, true)
    );
    assert_eq!((fill("campus").kind, fill("campus").scope), (RoleKind::System, ScopeKind::Campus));
    assert_eq!((fill("lead-ai").key.as_str(), fill("lead-ai").scope), ("ai_iglead", ScopeKind::Ig));
    assert_eq!(fill("lead-web").scope, ScopeKind::IgCampus);
    let reports = fill("reports");
    assert_eq!((reports.kind, reports.locked), (RoleKind::Access, false), "a capability grants through it");
    let webdev = fill("webdev");
    assert_eq!((webdev.kind, webdev.locked), (RoleKind::Label, false), "an unread capability grants nothing");
    assert_eq!(fill("student").kind, RoleKind::System);
}

#[test]
fn the_plan_scopes_group_lead_links_by_exact_code() {
    let seed = plan(&world());
    assert_eq!(seed.link_igs, [(s("link-1"), s("ig-ai")), (s("link-2"), s("ig-web"))]);
}

#[test]
fn keys_stay_unique_and_seeded_roles_are_left_alone() {
    let inputs = Inputs {
        roles: vec![
            RoleRow { id: s("old"), title: s("R&D"), key: Some(s("r_d")) },
            row("new-1", "R D"),
            row("new-2", "R-D"),
            row("blank", "%%"),
        ],
        ..Inputs::default()
    };
    let seed = plan(&inputs);
    let keys: Vec<(&str, &str)> = seed.roles.iter().map(|r| (r.id.as_str(), r.key.as_str())).collect();
    assert_eq!(keys, [("new-1", "r_d_2"), ("new-2", "r_d_3"), ("blank", "role")]);
}

#[test]
fn slugs_are_short_lower_case_and_never_end_in_a_separator() {
    let long = "A".repeat(59) + " B";
    assert_eq!(slug(&long).len(), 59, "cut at 60, then the trailing separator dropped");
    assert_eq!(slug("Tech Team"), "tech_team");
    assert_eq!(slug("---"), "role");
}

#[test]
fn system_titles_fold_case_but_need_a_code() {
    assert!(is_system("ADMINS") && is_system("Lead Enabler") && is_system("x campusigcolead"));
    assert!(!is_system(" CampusLead") && !is_system("Reports Team") && !is_system(""));
}

#[test]
fn differences_list_missing_extra_and_rescoped_grants() {
    let w = world();
    let code = code_grants(&w.roles, &w.dynamic_roles, &w.dynamic_users);
    let rows = |grants: &CodeGrants| -> Vec<(String, String, String)> {
        grants.roles.iter().map(|((r, p), rule)| (r.clone(), s(p.name()), s(rule.name()))).collect()
    };
    let users = vec![(s("user-1"), s("account.lookup"))];
    assert!(differences(&code, rows(&code), users.clone()).is_empty(), "a seeded table equals the code");

    let mut table = rows(&code);
    table.retain(|(r, p, _)| !(r == "admins" && p == "voucher.view"));
    for row in &mut table {
        if row.0 == "campus" && row.1 == "campus.read" {
            row.2 = s("everywhere");
        }
    }
    table.push((s("student"), s("voucher.view"), s("everywhere")));
    let got = differences(&code, table, vec![(s("user-9"), s("voucher.view"))]);
    assert_eq!(
        got.roles_missing,
        BTreeMap::from([
            ((s("admins"), s("voucher.view")), s("everywhere")),
            ((s("campus"), s("campus.read")), s("own_campus")),
        ])
    );
    assert_eq!(
        got.roles_extra,
        BTreeMap::from([
            ((s("campus"), s("campus.read")), s("everywhere")),
            ((s("student"), s("voucher.view")), s("everywhere")),
        ])
    );
    assert_eq!(got.users_missing, [(s("user-1"), s("account.lookup"))]);
    assert_eq!(got.users_extra, [(s("user-9"), s("voucher.view"))]);
    assert!(!got.is_empty());
}
