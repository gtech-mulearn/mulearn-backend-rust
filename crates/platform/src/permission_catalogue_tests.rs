//! Unit tests for [`super`]: the committed copy, labels, the sensitive
//! permissions, bundles and the resource rules.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::*;
use crate::permission::{Rule, role};

/// The meta areas of the plan's rule 15: each can make someone an Admin.
const META_AREAS: &[&str] = &["role", "capability", "user"];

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
    assert_eq!(sensitive, ["user.manage", "role.verify", "role.manage", "capability.manage"]);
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

/// The rules of `area`, in table order.
fn area_rules(area: &str) -> Vec<&'static Rule> {
    RULES.iter().filter(|r| r.area() == area).collect()
}

#[test]
fn a_bundle_is_a_whole_split_area_sharing_one_grant() {
    let mut names = BTreeSet::new();
    for bundle in BUNDLES {
        assert!(names.insert(bundle.name), "duplicate bundle {}", bundle.name);
        let (area, rest) = bundle.name.split_once('.').unwrap();
        assert_eq!(rest, "manage", "{}: a bundle is named area.manage", bundle.name);
        assert!(RULES.iter().all(|r| r.name != bundle.name), "{} is also a permission", bundle.name);
        let actions: Vec<&str> = bundle.actions.iter().map(|p| p.name()).collect();
        let whole: Vec<&str> = area_rules(area).iter().map(|r| r.name).collect();
        assert_eq!(actions, whole, "{}: a bundle holds every action of its area, in order", bundle.name);
        let grant = bundle.actions[0].rule().grant;
        assert!(bundle.actions.iter().all(|p| p.rule().grant == grant), "{}: one grant per bundle", bundle.name);
        assert!(!bundle.label.trim().is_empty(), "{} has no label", bundle.name);
    }
}

/// The action names of an area split by action.
const ACTIONS: &[&str] = &["view", "create", "edit", "delete", "import", "export"];

#[test]
fn an_area_has_a_bundle_exactly_when_it_is_split() {
    let areas: BTreeSet<&str> = RULES.iter().map(Rule::area).collect();
    for area in areas {
        let rules = area_rules(area);
        let split = rules.len() > 1 && rules.iter().all(|r| ACTIONS.contains(&r.name.split_once('.').unwrap().1));
        let bundled = BUNDLES.iter().any(|b| b.name == format!("{area}.manage"));
        assert_eq!(split, bundled, "{area}: a bundle exactly when the area is split into actions");
    }
    let first: Vec<usize> =
        BUNDLES.iter().map(|b| Permission::ALL.iter().position(|p| *p == b.actions[0]).unwrap()).collect();
    assert!(first.is_sorted(), "bundles follow the table order");
    let voucher = json()["bundles"].as_array().unwrap().iter().find(|b| b["name"] == "voucher.manage").cloned();
    assert_eq!(voucher.unwrap()["label"], "Voucher admin");
}
