//! Unit tests for [`super`]: the rule table, exact title matching and the
//! documented matrix. Database and Redis behaviour is tested end to end in
//! `crates/server/tests/api/permissions.rs`.

use super::*;

#[test]
fn rules_line_up_with_permissions() {
    assert_eq!(RULES.len(), Permission::ALL.len());
    let mut names = BTreeSet::new();
    for (i, p) in Permission::ALL.iter().enumerate() {
        assert_eq!(RULES[i].permission, *p, "RULES[{i}] must hold the rule of {p:?}");
        assert_eq!(p.rule().permission, *p);
        let (module, action) = p.name().split_once('.').expect("module.action");
        let ok = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        assert!(ok(module) && ok(action), "{} is not module.action", p.name());
        assert!(names.insert(p.name()), "duplicate name {}", p.name());
        assert!(
            !RULES[i].grant.everywhere.is_empty() || RULES[i].grant.per_ig_lead,
            "{} is granted to no one",
            p.name()
        );
    }
}

#[test]
fn data_roles_never_grant_access() {
    for rule in RULES {
        for title in rule.grant.everywhere {
            assert!(!DATA_ROLES.contains(title), "{} is granted through data role {title}", rule.name);
        }
    }
}

#[test]
fn titles_match_exactly() {
    let rule = Permission::CommunityPartnerCreate.rule();
    for (titles, everywhere) in [
        (&["Admins"][..], true),
        (&["Associate"], true),
        (&["IG Lead"], true),
        (&["admins"], false),
        (&["Admins "], false),
        (&["IG lead"], false),
        (&["Student", "Mentor", "Enabler"], false),
        (&["AI IGLead"], false),
    ] {
        assert_eq!(RoleSet::from_titles(titles.iter().copied()).grants_everywhere(rule), everywhere, "{titles:?}");
    }
    let location = Permission::LocationCreate.rule();
    assert!(!RoleSet::from_titles(["Associate", "IG Lead"]).grants_everywhere(location));
}

#[test]
fn wave_5a_rules_follow_django() {
    use Permission::*;
    for (permission, granted, refused) in [
        (CapabilityView, &["Admins"][..], &["Fellow", "Associate", "Tech Team"][..]),
        (CapabilityGrant, &["Admins"], &["Fellow", "Associate", "Tech Team"]),
        (CapabilityRevoke, &["Admins"], &["Fellow", "Associate", "Tech Team"]),
        (ErrorLogView, &["Admins", "Fellow", "Tech Team"], &["Associate", "tech team", "Discord Moderator"]),
        (ErrorLogClear, &["Admins"], &["Fellow", "Tech Team"]),
        (DiscordModerate, &["Admins"], &["Discord Moderator", "Fellow", "Tech Team"]),
        (TaskReportEdit, &["Admins", "Fellow"], &["Associate", "Tech Team"]),
        (VoucherView, &["Admins", "Fellow", "Associate"], &["Tech Team", "IG Lead", "Company"]),
        (ShortLinkView, &["Admins", "Fellow", "Associate"], &["Tech Team", "IG Lead", "Company"]),
    ] {
        let rule = permission.rule();
        for title in granted {
            assert!(RoleSet::from_titles([*title]).grants_everywhere(rule), "{title} grants {}", rule.name);
        }
        for title in refused {
            assert!(!RoleSet::from_titles([*title]).grants_everywhere(rule), "{title} must not grant {}", rule.name);
        }
        assert!(!rule.grant.per_ig_lead, "{} is not scoped to IGs", rule.name);
    }
    // Only the Discord pages take a capability, and so Django's other refusal text.
    let discord = DiscordModerate.rule();
    assert_eq!(discord.grant.capability, Some(crate::capability::kind::DISCORD_MODERATION));
    assert_eq!(discord.refusal(), PERMISSION_REQUIRED_MESSAGE);
    for p in [
        CapabilityView,
        CapabilityGrant,
        CapabilityRevoke,
        ErrorLogView,
        ErrorLogClear,
        TaskReportEdit,
        VoucherView,
        ShortLinkView,
    ] {
        assert_eq!((p.rule().grant.capability, p.rule().refusal()), (None, ROLE_REQUIRED_MESSAGE), "{}", p.name());
    }
}

#[test]
fn per_ig_lead_codes_skip_other_titles() {
    let roles =
        RoleSet::from_titles(["AI IGLead", "Web Dev IGLead", "BC CampusIGLead", "CRE CampusIGCoLead", "IGLead"]);
    assert_eq!(roles.per_ig_lead_codes().collect::<Vec<_>>(), ["AI", "Web Dev"]);
}

#[test]
fn access_covers_only_its_groups() {
    let some = Access::InIgs(BTreeSet::from(["ig-1".to_owned()]));
    assert!(some.covers_ig("ig-1") && !some.covers_ig("ig-2") && !some.covers_ig("IG-1"));
    assert!(Access::Everywhere.covers_ig("any"));
    assert!(!Access::Nowhere.covers_ig("ig-1"));
}

#[test]
fn cache_keys_follow_django() {
    assert_eq!(user_key(" 0F1E-ab "), "0f1eab");
    assert_eq!(DjangoCache::key(&version_name("A-b")), ":1:verified_roles:version:ab");
}

/// The rows of the `Permissions` table in `docs/roles/permission-matrix.md`.
fn documented_rows() -> Vec<String> {
    let doc = include_str!("../../../docs/roles/permission-matrix.md");
    let start = doc.find("### Permissions").expect("a `### Permissions` section");
    doc[start..]
        .lines()
        .skip_while(|l| !l.starts_with("| `"))
        .take_while(|l| l.starts_with('|'))
        .map(str::to_owned)
        .collect()
}

fn expected_row(rule: &Rule) -> String {
    let mut granted: Vec<String> = rule.grant.everywhere.iter().map(|t| format!("{t} (everywhere)")).collect();
    if rule.grant.per_ig_lead {
        granted.push("`{code} IGLead` (that IG only)".to_owned());
    }
    if let Some(kind) = rule.grant.capability {
        granted.push(format!("holders of the `{kind}` capability (everywhere)"));
    }
    format!("| `{}` | {} | {} |", rule.name, rule.label, granted.join(", "))
}

#[test]
fn matrix_doc_matches_the_table() {
    let expected: Vec<String> = RULES.iter().map(expected_row).collect();
    assert_eq!(documented_rows(), expected, "update docs/roles/permission-matrix.md `### Permissions`");
}
