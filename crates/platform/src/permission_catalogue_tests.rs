//! Unit tests for [`super`]: the committed copy, labels, the sensitive
//! permissions and the resource rules.

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::*;
use crate::permission::role;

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
