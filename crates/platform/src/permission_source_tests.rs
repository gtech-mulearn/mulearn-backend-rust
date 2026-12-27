//! Unit tests for [`super`]: the source settings and how grant rows become
//! held grants.

use std::collections::{BTreeSet, HashMap};

use super::*;
use crate::permission::Access;

fn s(v: &str) -> String {
    v.to_owned()
}

/// The grants of [`sourced`], without their sources.
fn held(links: &[Link], by_code: &HashMap<String, String>, table: &RoleGrants, direct: Vec<DirectRow>) -> Vec<Held> {
    sourced(links, by_code, table, direct).into_iter().map(|s| s.held).collect()
}

#[test]
fn the_source_defaults_to_the_code_table() {
    for source in [None, Some(""), Some("code"), Some(" code ")] {
        let config = AccessConfig::parse(source, None).unwrap();
        assert_eq!(config, AccessConfig::default(), "{source:?}");
        assert!(!config.grants_decide(Permission::VoucherView));
    }
}

#[test]
fn shadow_and_grants_are_read_exactly() {
    assert_eq!(AccessConfig::parse(Some("shadow"), None).unwrap().source, AccessSource::Shadow);
    let grants = AccessConfig::parse(Some("grants"), None).unwrap();
    assert_eq!(grants.source, AccessSource::Grants);
    assert!(Permission::ALL.iter().all(|p| grants.grants_decide(*p)), "every area without a list");
    assert!(!AccessConfig::parse(Some("shadow"), None).unwrap().grants_decide(Permission::VoucherView));
    for bad in ["Grants", "grant", "db", "on"] {
        assert!(AccessConfig::parse(Some(bad), None).is_err(), "{bad}");
    }
}

#[test]
fn grant_areas_limit_the_switch_to_their_areas() {
    let config = AccessConfig::parse(Some("grants"), Some(" voucher ,, ig ")).unwrap();
    assert_eq!(config.grant_areas, Some(BTreeSet::from([s("ig"), s("voucher")])));
    assert!(config.grants_decide(Permission::VoucherDelete) && config.grants_decide(Permission::IgEdit));
    assert!(!config.grants_decide(Permission::EventCreate));
    assert_eq!(
        AccessConfig::parse(Some("grants"), Some(" , ")).unwrap().grant_areas,
        None,
        "an empty list is every area"
    );
}

#[test]
fn grant_areas_must_be_real_areas_and_need_the_grants_source() {
    assert!(AccessConfig::parse(Some("grants"), Some("voucher,vouchers")).is_err());
    assert!(AccessConfig::parse(Some("grants"), Some("voucher.view")).is_err(), "an area, not a permission");
    assert!(AccessConfig::parse(Some("shadow"), Some("voucher")).is_err());
    assert!(AccessConfig::parse(None, Some("voucher")).is_err());
}

#[test]
fn role_grant_rows_are_grouped_by_role_and_unknown_rows_skipped() {
    let table = role_grants(vec![
        (s("r1"), s("voucher.view"), s("everywhere")),
        (s("r1"), s("ig.edit"), s("assigned")),
        (s("r2"), s("voucher.manage"), s("everywhere")),
        (s("r2"), s("voucher.view"), s("own_company")),
        (s("r3"), s("campus.read"), s("own_campus")),
    ]);
    assert_eq!(
        table.get("r1"),
        Some(&vec![(Permission::VoucherView, ScopeRule::Everywhere), (Permission::IgEdit, ScopeRule::Assigned)])
    );
    assert_eq!(table.get("r2"), None, "both rows unknown");
    assert_eq!(table.get("r3"), Some(&vec![(Permission::CampusRead, ScopeRule::OwnCampus)]));
}

#[test]
fn assigned_role_grants_take_the_link_group_or_the_title_code() {
    let table = role_grants(vec![
        (s("lead-ai"), s("ig.edit"), s("assigned")),
        (s("lead-web"), s("ig.edit"), s("assigned")),
        (s("lead-x"), s("ig.edit"), s("assigned")),
        (s("admins"), s("voucher.view"), s("everywhere")),
    ]);
    let links = [
        (s("l1"), s("lead-ai"), s("AI IGLead"), Some(s("ig-ai-link"))),
        (s("l2"), s("lead-web"), s("WEB IGLead"), None),
        (s("l3"), s("lead-x"), s("ai IGLead"), None),
        (s("l4"), s("admins"), s("Admins"), Some(s("ig-ignored"))),
    ];
    let by_code = HashMap::from([(s("WEB"), s("ig-web")), (s("AI"), s("ig-ai"))]);
    let effective = Effective::from_held(held(&links, &by_code, &table, vec![]));
    assert_eq!(
        effective.access(Permission::IgEdit),
        Access::InIgs(BTreeSet::from([s("ig-ai-link"), s("ig-web")])),
        "the link's own group wins; codes match exactly"
    );
    let admins = held(&links[3..], &by_code, &table, vec![]);
    assert_eq!(admins, [Held { permission: Permission::VoucherView, rule: ScopeRule::Everywhere, ig: None }]);
}

#[test]
fn links_to_roles_without_grants_hold_nothing() {
    let links = [(s("l"), s("student"), s("Student"), None)];
    assert_eq!(held(&links, &HashMap::new(), &RoleGrants::new(), vec![]), []);
}

#[test]
fn direct_grants_keep_a_group_only_when_assigned() {
    let direct = vec![
        (s("d1"), s("ig.edit"), s("assigned"), Some(s("ig-1"))),
        (s("d2"), s("voucher.view"), s("everywhere"), Some(s("ig-stray"))),
        (s("d3"), s("nope.view"), s("everywhere"), None),
        (s("d4"), s("voucher.edit"), s("somewhere"), None),
    ];
    let got = held(&[], &HashMap::new(), &RoleGrants::new(), direct);
    assert_eq!(
        got,
        [
            Held { permission: Permission::IgEdit, rule: ScopeRule::Assigned, ig: Some(s("ig-1")) },
            Held { permission: Permission::VoucherView, rule: ScopeRule::Everywhere, ig: None },
        ]
    );
}

#[test]
fn each_grant_names_its_link_or_direct_grant() {
    let table = role_grants(vec![(s("r"), s("voucher.view"), s("everywhere")), (s("r"), s("ig.edit"), s("assigned"))]);
    let links = [(s("link-1"), s("r"), s("Desk"), Some(s("ig-1")))];
    let direct = vec![(s("grant-1"), s("voucher.edit"), s("everywhere"), None)];
    let got: Vec<(Permission, Because)> =
        sourced(&links, &HashMap::new(), &table, direct).into_iter().map(|s| (s.held.permission, s.because)).collect();
    let link = Because::Link { role_id: s("r"), link_id: s("link-1") };
    assert_eq!(
        got,
        [
            (Permission::VoucherView, link.clone()),
            (Permission::IgEdit, link),
            (Permission::VoucherEdit, Because::Direct { id: s("grant-1") }),
        ]
    );
}
