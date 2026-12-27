//! Unit tests for [`super`]: scope rule names, the rules a role may use, and
//! folding held grants into decisions.

use std::collections::BTreeSet;

use super::*;

fn held(permission: Permission, rule: ScopeRule, ig: Option<&str>) -> Held {
    Held { permission, rule, ig: ig.map(str::to_owned) }
}

fn igs(ids: &[&str]) -> Access {
    Access::InIgs(ids.iter().map(|id| (*id).to_owned()).collect())
}

#[test]
fn every_permission_is_found_by_its_name() {
    for p in Permission::ALL {
        assert_eq!(Permission::named(p.name()), Some(*p));
    }
    assert_eq!(Permission::named(""), None);
    assert_eq!(Permission::named("Voucher.create"), None, "names match exactly");
}

#[test]
fn scope_rules_round_trip_through_their_names() {
    for rule in ScopeRule::ALL {
        assert_eq!(ScopeRule::parse(rule.name()), Some(rule));
    }
    assert_eq!(ScopeRule::parse("own_company"), None);
    assert_eq!(ScopeRule::parse(" everywhere"), None);
}

#[test]
fn each_scope_kind_has_the_rule_its_titles_use_today() {
    let rules: Vec<ScopeRule> = ScopeKind::ALL.iter().map(|k| ScopeRule::for_kind(*k)).collect();
    assert_eq!(
        rules,
        [
            ScopeRule::Everywhere,
            ScopeRule::Assigned,
            ScopeRule::Assigned,
            ScopeRule::OwnCampus,
            ScopeRule::OwnZone,
            ScopeRule::OwnDistrict
        ]
    );
}

#[test]
fn a_role_may_use_only_the_rules_its_permission_is_held_with_today() {
    use ScopeRule::{Assigned, Everywhere, OwnDistrict, OwnZone};
    assert_eq!(ScopeRule::allowed(Permission::VoucherView, ScopeKind::None), [Everywhere]);
    assert_eq!(ScopeRule::allowed(Permission::VoucherView, ScopeKind::Zone), [Everywhere], "no zonal voucher scope");
    assert_eq!(ScopeRule::allowed(Permission::ZonalDashboard, ScopeKind::Zone), [OwnZone]);
    assert_eq!(ScopeRule::allowed(Permission::ZonalDashboard, ScopeKind::District), []);
    assert_eq!(ScopeRule::allowed(Permission::DistrictDashboard, ScopeKind::District), [OwnDistrict]);
    assert_eq!(ScopeRule::allowed(Permission::IgEdit, ScopeKind::Ig), [Everywhere, Assigned]);
    assert_eq!(ScopeRule::allowed(Permission::IgEdit, ScopeKind::IgCampus), [Everywhere], "per-group, not campus");
}

#[test]
fn any_unassigned_grant_holds_the_permission_everywhere() {
    for rule in [ScopeRule::Everywhere, ScopeRule::OwnCampus, ScopeRule::OwnZone, ScopeRule::OwnDistrict] {
        let effective = Effective::from_held([held(Permission::CampusRead, rule, None)]);
        assert_eq!(effective.access(Permission::CampusRead), Access::Everywhere, "{rule:?}");
        assert_eq!(effective.access(Permission::CampusManage), Access::Nowhere, "only what is granted");
    }
}

#[test]
fn assigned_grants_collect_their_groups() {
    let effective = Effective::from_held([
        held(Permission::IgEdit, ScopeRule::Assigned, Some("ig-1")),
        held(Permission::IgEdit, ScopeRule::Assigned, Some("ig-2")),
        held(Permission::IgEdit, ScopeRule::Assigned, Some("ig-1")),
    ]);
    assert_eq!(effective.access(Permission::IgEdit), igs(&["ig-1", "ig-2"]));
}

#[test]
fn an_assigned_grant_without_a_group_grants_nothing() {
    let effective = Effective::from_held([held(Permission::IgEdit, ScopeRule::Assigned, None)]);
    assert_eq!(effective.access(Permission::IgEdit), Access::Nowhere);
    assert!(effective.held().is_empty(), "nothing listed");
}

#[test]
fn everywhere_wins_over_groups_in_either_order() {
    let group = held(Permission::IgEdit, ScopeRule::Assigned, Some("ig-1"));
    let all = held(Permission::IgEdit, ScopeRule::Everywhere, None);
    for order in [[group.clone(), all.clone()], [all, group]] {
        assert_eq!(Effective::from_held(order).access(Permission::IgEdit), Access::Everywhere);
    }
}

#[test]
fn held_lists_permissions_in_catalogue_order() {
    let effective = Effective::from_held([
        held(Permission::VoucherView, ScopeRule::Everywhere, None),
        held(Permission::IgEdit, ScopeRule::Assigned, Some("ig-1")),
        held(Permission::LocationView, ScopeRule::Everywhere, None),
    ]);
    let names: Vec<&str> = effective.held().iter().map(|(p, _)| p.name()).collect();
    let mut expected = [Permission::VoucherView, Permission::IgEdit, Permission::LocationView];
    expected.sort_by_key(|p| *p as usize);
    assert_eq!(names, expected.iter().map(|p| p.name()).collect::<Vec<_>>());
    let ig = effective.held().into_iter().find(|(p, _)| *p == Permission::IgEdit).map(|(_, a)| a.clone());
    assert_eq!(ig, Some(Access::InIgs(BTreeSet::from(["ig-1".to_owned()]))));
}
