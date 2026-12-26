//! Unit tests of [`super`]: the type list, the refusals and the audit data
//! of the writes. The writes themselves run against the database in
//! `crates/server/tests/api/capabilities/`.

use super::write::Named;
use super::*;

#[test]
fn the_types_are_djangos_in_enum_order() {
    // utils/types.py ManagementType, as `types/` lists them.
    let django = [
        "Campus",
        "Hackathon",
        "User Management",
        "Manage Organization",
        "Task Management",
        "Interest Group",
        "College Levels",
        "Karma Voucher",
        "Error Log",
        "Dynamic Type",
        "Manage Roles",
        "Manage Locations",
        "Channels",
        "Url Shortener",
        "Discord Moderation",
        "Push Notifications",
        "Achievement Management",
        "LC Reports",
    ];
    assert_eq!(kind::ALL, django);
    assert!(kind::ALL.iter().all(|k| kind::is_known(k)));
    for near in ["campus", "Discord moderation", "LC Reports ", "Url  Shortener", "Events"] {
        assert!(!kind::is_known(near), "{near:?} is not a type");
    }
}

#[test]
fn refusals_say_what_django_says() {
    for (refusal, text) in [
        (Refusal::UnknownType, "Enter a valid type"),
        (Refusal::UnknownRole, "Enter a valid role"),
        (Refusal::UnknownUser, "Enter a valid user"),
        (Refusal::NoGrant(Grantee::Role), "Invalid Dynamic Role"),
        (Refusal::NoGrant(Grantee::User), "Invalid Dynamic User"),
        (Refusal::Exists(Grantee::Role), "Dynamic Role already exists"),
        (Refusal::Exists(Grantee::User), "Dynamic User already exists"),
        (Refusal::LearnerRole("Web Dev".into()), "'Web Dev' is held by every learner and cannot hold a capability."),
    ] {
        assert_eq!(refusal.text(), text);
    }
}

#[test]
fn learner_roles_are_student_and_member_labels_only() {
    let label = Some("Web Dev Interest Group Member");
    for (title, execom, description, learner) in [
        ("Student", false, None, true),
        ("stüdent", false, None, true),
        ("Web Dev", false, label, true),
        ("Web Dev", true, label, false),
        ("Web Dev", false, Some("Web Dev Interest Group Lead"), false),
        ("Associate", false, Some("Associate Interest Group Member"), false),
        ("Discord Moderator", false, None, false),
        ("Student Lead", false, None, false),
    ] {
        assert_eq!(is_learner_role(title, execom, description), learner, "{title:?} {execom} {description:?}");
    }
}

#[test]
fn audit_data_names_the_type_and_the_role_or_user() {
    let role = Named { id: "r-1".into(), title: Some("Fellow".into()) };
    assert_eq!(
        role.data(Grantee::Role, kind::DISCORD_MODERATION),
        serde_json::json!({"type": "Discord Moderation", "role": "r-1", "title": "Fellow"})
    );
    let user = Named { id: "u-1".into(), title: None };
    assert_eq!(user.data(Grantee::User, kind::CAMPUS), serde_json::json!({"type": "Campus", "user_id": "u-1"}));
}
