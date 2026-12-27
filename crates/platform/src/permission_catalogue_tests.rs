//! Unit tests for [`super`]: the committed copy, labels, the sensitive
//! permissions, bundles and the resource rules.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::*;
use crate::permission::{Grant, role};

/// The meta areas of the plan's rule 15: each can make someone an Admin.
const META_AREAS: &[&str] = &["role", "capability", "user", "access"];

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn the_committed_copy_is_current() {
    let path = workspace().join("docs/roles/catalogue.json");
    let fresh = serde_json::to_string_pretty(&json()).unwrap() + "\n";
    if std::env::var_os("MULEARN_RS_BLESS_CATALOGUE").is_some() {
        std::fs::write(&path, &fresh).unwrap();
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(committed == fresh, "docs/roles/catalogue.json is stale: rerun with MULEARN_RS_BLESS_CATALOGUE=1");
}

#[test]
fn the_copy_lists_every_permission_once_in_table_order() {
    let catalogue = json();
    let names: Vec<&str> =
        catalogue["permissions"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, Permission::ALL.iter().map(|p| p.name()).collect::<Vec<_>>());
    let first = &catalogue["permissions"][0];
    assert_eq!(first["everywhere"], serde_json::json!(RULES[0].grant.everywhere));
    assert_eq!(first["label"], RULES[0].label);
}

#[test]
fn every_label_is_set_and_distinct() {
    let mut seen = BTreeSet::new();
    for rule in RULES {
        assert!(!rule.label.trim().is_empty(), "{} has no label", rule.name);
        assert!(seen.insert(rule.label), "{} repeats the label {:?}", rule.name, rule.label);
    }
}

#[test]
fn meta_areas_are_admin_only_and_only_they_are_sensitive() {
    for rule in RULES {
        let meta = META_AREAS.contains(&rule.area());
        if meta {
            let admin_only = rule.grant.everywhere == [role::ADMINS] && !rule.grant.per_ig_lead;
            assert!(admin_only && rule.grant.capability.is_none(), "{} is in a meta area: Admins only", rule.name);
        }
        assert_eq!(rule.sensitive, meta, "{}: sensitive is for the meta areas", rule.name);
    }
    let sensitive: Vec<&str> = RULES.iter().filter(|r| r.sensitive).map(|r| r.name).collect();
    assert_eq!(
        sensitive,
        [
            "user.view",
            "user.export",
            "user.edit",
            "user.delete",
            "role.verify",
            "role.manage",
            "capability.view",
            "capability.grant",
            "capability.revoke",
            "access.view",
            "access.edit",
        ]
    );
}

#[test]
fn resource_rules_name_permissions_and_point_at_code() {
    let mut names = BTreeSet::new();
    for rule in RESOURCE_RULES {
        assert!(names.insert(rule.name), "duplicate resource rule {}", rule.name);
        assert!(!rule.narrows.is_empty() && !rule.rule.is_empty(), "{} is empty", rule.name);
        assert!(workspace().join(rule.code).is_file(), "{}: no file {}", rule.name, rule.code);
        for p in rule.narrows {
            assert!(!p.rule().sensitive, "{} narrows the sensitive {}", rule.name, p.name());
        }
    }
    let catalogue = json();
    assert_eq!(
        catalogue["resource_rules"][3]["narrows"],
        serde_json::json!(["intern.self", "intern.minutes_read", "intern.manage"])
    );
}

/// The names of the rules of `area` that hold `grant`, in table order.
fn sharing(area: &str, grant: Grant) -> Vec<&'static str> {
    RULES.iter().filter(|r| r.area() == area && r.grant == grant).map(|r| r.name).collect()
}

#[test]
fn a_bundle_holds_the_actions_of_its_area_that_share_its_grant() {
    let mut names = BTreeSet::new();
    for bundle in BUNDLES {
        assert!(names.insert(bundle.name), "duplicate bundle {}", bundle.name);
        let area = bundle.actions[0].rule().area();
        assert!(bundle.name.strip_prefix(area).is_some_and(|r| r.starts_with('.')), "{}: named in {area}", bundle.name);
        assert!(RULES.iter().all(|r| r.name != bundle.name), "{} is also a permission", bundle.name);
        let actions: Vec<&str> = bundle.actions.iter().map(|p| p.name()).collect();
        let grant = bundle.actions[0].rule().grant;
        assert_eq!(actions, sharing(area, grant), "{}: every action of {area} with its grant, in order", bundle.name);
        assert!(!bundle.label.trim().is_empty(), "{} has no label", bundle.name);
    }
}

#[test]
fn actions_of_an_area_sharing_a_grant_are_bundled() {
    for rule in RULES {
        let shared = sharing(rule.area(), rule.grant).len() > 1;
        let bundled = BUNDLES.iter().any(|b| b.actions.iter().any(|p| p.name() == rule.name));
        assert_eq!(shared, bundled, "{}: bundled exactly when another action of its area shares its grant", rule.name);
    }
    let first: Vec<usize> =
        BUNDLES.iter().map(|b| Permission::ALL.iter().position(|p| *p == b.actions[0]).unwrap()).collect();
    assert!(first.is_sorted(), "bundles follow the table order");
    let voucher = json()["bundles"].as_array().unwrap().iter().find(|b| b["name"] == "voucher.manage").cloned();
    assert_eq!(voucher.unwrap()["label"], "Voucher admin");
}

#[test]
fn every_rule_names_the_scopes_its_holders_use() {
    use crate::permission::ScopeKind::{self, Campus, District, Ig, None, Zone};
    for rule in RULES {
        let scopes = rule.scopes();
        assert!(!scopes.is_empty() && scopes.is_sorted(), "{}: {scopes:?}", rule.name);
        assert_eq!(scopes.contains(&Ig), rule.grant.per_ig_lead, "{}: Ig exactly for per-IG leads", rule.name);
        if META_AREAS.contains(&rule.area()) {
            assert_eq!(scopes, [None], "{}: a meta area is everywhere or nowhere", rule.name);
        }
    }
    let of = |p: Permission| p.rule().scopes();
    assert_eq!(of(Permission::EventCreate), [None, Ig, Campus, Zone, District]);
    assert_eq!(of(Permission::ZonalDashboard), [Zone]);
    assert_eq!(of(Permission::DistrictDashboard), [District]);
    assert_eq!(of(Permission::OrgLinkVerify), [None, Campus]);
    assert_eq!(of(Permission::CampusViewSessions), [None, Campus]);
    assert!(ScopeKind::ALL.is_sorted());
    let catalogue = json();
    assert_eq!(catalogue["permissions"][0]["scopes"], serde_json::json!(["none"]), "the catalogue carries the names");
}
