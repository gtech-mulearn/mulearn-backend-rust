//! Every column that names an organisation ([`RELATIONS`]) and what a merge
//! does with the source's rows in it ([`Kind`]), as SQL built from code
//! only: table and column names are constants, and both organisations' ids
//! are bound values ([`Id`]).
//!
//! Django's `OrganizationMergerSerializer` walked the model's reverse
//! relations and moved the first foreign key to `Organization` of each model
//! (W3-ORG-4: an event's `organiser_org` never moved, and was set NULL when
//! the source went); tables Django has no foreign key in (`company`,
//! `company_collaboration`, the bot's `orgbot_*`) kept pointing at the
//! deleted row. The list here names every column, and a test checks it
//! against the schema and against the delete's
//! [`USES`](crate::institute::remove::USES).

/// Which organisation a bound `?` takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Id {
    /// The organisation merged into, which stays.
    Dest,
    /// The organisation merged away, deleted at the end.
    Source,
}

/// What a merge does with one column's source rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Every row moves to the destination.
    Move,
    /// One row per organisation (owner Q3; W3-ORG-5: Django deleted the
    /// destination's): the source's moves only when the destination has
    /// none, and is deleted otherwise.
    One,
    /// The `college` row: [`Kind::One`] when the destination is a College;
    /// for any other type the source's is deleted, as no other type has one.
    College,
    /// Unique together with the named column: a source row moves unless the
    /// destination has a row with the same value there; then it is deleted
    /// (Django answered 500 on the unique key).
    Unique(&'static str),
    /// Memberships (W3-ORG-6: Django left two links for a user in both
    /// organisations): the destination's links of a user the source also
    /// has become verified when the source's was, the source's are deleted,
    /// and the rest move.
    Members,
}

/// One column naming an organisation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Relation {
    /// Table.
    pub table: &'static str,
    /// Column holding the organisation's id.
    pub column: &'static str,
    /// The preview's `model`: Django's `_meta.model_name`, or the table for
    /// a table Django has no model of.
    pub model: &'static str,
    /// The preview's `field_name`: Django's field.
    pub field: &'static str,
    /// What the merge does with the source's rows.
    pub kind: Kind,
}

/// Every column naming an organisation, in the order the preview lists them.
pub const RELATIONS: [Relation; 23] = [
    rel("user_organization_link", "org_id", "userorganizationlink", "org", Kind::Members),
    rel("college", "org_id", "college", "org", Kind::College),
    rel("org_discord_link", "org_id", "orgdiscordlink", "org", Kind::One),
    rel("org_karma_log", "org_id", "orgkarmalog", "org", Kind::Move),
    rel("unverified_organization", "org_id", "unverifiedorganization", "org", Kind::Move),
    rel("enabler_campus_note", "campus_id", "enablercampusnote", "campus", Kind::Move),
    rel("college_showcase", "org_id", "collegeshowcase", "org", Kind::One),
    rel("campus_ig_chapter", "org_id", "campusigchapter", "org", Kind::Unique("ig_id")),
    rel("campus_social_link", "org_id", "campussociallink", "org", Kind::Unique("platform")),
    rel("learning_circle", "org_id", "learningcircle", "org", Kind::Move),
    rel("task_list", "org_id", "tasklist", "org", Kind::Move),
    rel("hackathon", "org_id", "hackathon", "org", Kind::Move),
    rel("launchpad_user_college_link", "college_id", "launchpadusercollegelink", "college", Kind::Move),
    rel("events", "scope_org_id", "event", "scope_org", Kind::Move),
    rel("events", "organiser_org_id", "event", "organiser_org", Kind::Move),
    rel("ig_opportunity", "org_id", "igopportunity", "org", Kind::Move),
    rel("user_mentor", "org_id", "usermentor", "org", Kind::Move),
    rel("mentor_application", "org_id", "mentorapplication", "org", Kind::Move),
    rel("problem_statement", "community_id", "problemstatement", "community", Kind::Move),
    rel("company", "org_id", "company", "org", Kind::Move),
    rel("company_collaboration", "target_org_id", "collaboration", "target_org_id", Kind::Move),
    rel("orgbot_channel", "org_id", "orgbot_channel", "org_id", Kind::Move),
    rel("orgbot_tasks", "org_id", "orgbot_tasks", "org_id", Kind::Move),
];

const fn rel(
    table: &'static str,
    column: &'static str,
    model: &'static str,
    field: &'static str,
    kind: Kind,
) -> Relation {
    Relation { table, column, model, field, kind }
}

/// Which of the source's rows `s` a merge deletes instead of moving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dropped {
    /// None: every row moves.
    Never,
    /// Every row.
    Always,
    /// The rows this SQL test holds for; its one `?` is the destination.
    When(String),
}

/// One statement and the organisation each `?` takes, in order.
pub type Statement = (String, Vec<Id>);

impl Relation {
    /// `table.column`, as the audit row counts it.
    pub fn name(&self) -> String {
        format!("{}.{}", self.table, self.column)
    }

    /// The source rows deleted, for a destination that is a College or not.
    ///
    /// ```
    /// use orgs::merge::relations::{Dropped, Kind, RELATIONS};
    /// let chapters = RELATIONS.iter().find(|r| r.kind == Kind::Unique("ig_id")).unwrap();
    /// assert_eq!(
    ///     chapters.dropped(true),
    ///     Dropped::When("EXISTS (SELECT 1 FROM `campus_ig_chapter` d WHERE d.`org_id` = ? AND d.`ig_id` = s.`ig_id`)".into())
    /// );
    /// assert_eq!(RELATIONS[1].dropped(false), Dropped::Always, "the college row of a College merged into a School");
    /// assert_eq!(RELATIONS[3].dropped(true), Dropped::Never);
    /// ```
    pub fn dropped(&self, dest_is_college: bool) -> Dropped {
        let (t, c) = (self.table, self.column);
        let paired =
            |k: &str| Dropped::When(format!("EXISTS (SELECT 1 FROM `{t}` d WHERE d.`{c}` = ? AND d.`{k}` = s.`{k}`)"));
        match self.kind {
            Kind::Move => Dropped::Never,
            Kind::College if !dest_is_college => Dropped::Always,
            Kind::One | Kind::College => Dropped::When(format!("EXISTS (SELECT 1 FROM `{t}` d WHERE d.`{c}` = ?)")),
            Kind::Unique(k) => paired(k),
            Kind::Members => paired("user_id"),
        }
    }

    /// The statements of a merge, in order: the deletes first, then the move.
    ///
    /// ```
    /// use orgs::merge::relations::{Id, RELATIONS};
    /// let (sql, ids) = &RELATIONS[3].statements(true)[0];
    /// assert_eq!(sql, "UPDATE `org_karma_log` SET `org_id` = ? WHERE `org_id` = ?");
    /// assert_eq!(ids, &[Id::Dest, Id::Source]);
    /// ```
    pub fn statements(&self, dest_is_college: bool) -> Vec<Statement> {
        let (t, c) = (self.table, self.column);
        let moved = (format!("UPDATE `{t}` SET `{c}` = ? WHERE `{c}` = ?"), vec![Id::Dest, Id::Source]);
        let paired = |k: &str| {
            let sql =
                format!("DELETE s FROM `{t}` s JOIN `{t}` d ON d.`{c}` = ? AND d.`{k}` = s.`{k}` WHERE s.`{c}` = ?");
            (sql, vec![Id::Dest, Id::Source])
        };
        match self.kind {
            Kind::Move => vec![moved],
            Kind::College if !dest_is_college => vec![(format!("DELETE FROM `{t}` WHERE `{c}` = ?"), vec![Id::Source])],
            Kind::One | Kind::College => {
                let sql = format!("DELETE s FROM `{t}` s JOIN `{t}` d ON d.`{c}` = ? WHERE s.`{c}` = ?");
                vec![(sql, vec![Id::Dest, Id::Source]), moved]
            }
            Kind::Unique(k) => vec![paired(k), moved],
            Kind::Members => {
                let verified = format!(
                    "UPDATE `{t}` d JOIN `{t}` s ON s.`{c}` = ? AND s.user_id = d.user_id AND s.verified = 1 \
                     SET d.verified = 1 WHERE d.`{c}` = ?"
                );
                vec![(verified, vec![Id::Source, Id::Dest]), paired("user_id"), moved]
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_deletes_before_it_moves() {
        let members = RELATIONS[0].statements(true);
        assert_eq!(members.len(), 3);
        assert_eq!(
            members[0].0,
            "UPDATE `user_organization_link` d JOIN `user_organization_link` s ON s.`org_id` = ? AND s.user_id = d.user_id \
             AND s.verified = 1 SET d.verified = 1 WHERE d.`org_id` = ?"
        );
        assert_eq!(members[0].1, [Id::Source, Id::Dest]);
        assert_eq!(
            members[1].0,
            "DELETE s FROM `user_organization_link` s JOIN `user_organization_link` d ON d.`org_id` = ? \
             AND d.`user_id` = s.`user_id` WHERE s.`org_id` = ?"
        );
        assert_eq!(members[2].0, "UPDATE `user_organization_link` SET `org_id` = ? WHERE `org_id` = ?");
        let college = RELATIONS[1].statements(true);
        assert_eq!(college[0].0, "DELETE s FROM `college` s JOIN `college` d ON d.`org_id` = ? WHERE s.`org_id` = ?");
        assert_eq!(college[1].1, [Id::Dest, Id::Source]);
        assert_eq!(
            RELATIONS[1].statements(false),
            [("DELETE FROM `college` WHERE `org_id` = ?".to_owned(), vec![Id::Source])]
        );
        let one = RELATIONS[2].statements(false);
        assert_eq!(one.len(), 2, "only the college row follows the destination's type");
        assert_eq!(RELATIONS[2].dropped(false), RELATIONS[2].dropped(true));
        let social = RELATIONS[8].statements(true);
        assert!(social[0].0.contains("d.`platform` = s.`platform`"), "{}", social[0].0);
    }

    #[test]
    fn each_column_is_named_once_and_events_move_both() {
        let mut names: Vec<String> = RELATIONS.iter().map(Relation::name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), RELATIONS.len());
        let events: Vec<&str> = RELATIONS.iter().filter(|r| r.table == "events").map(|r| r.column).collect();
        assert_eq!(events, ["scope_org_id", "organiser_org_id"], "W3-ORG-4");
        assert_eq!(RELATIONS[13].name(), "events.scope_org_id");
    }

    #[test]
    fn the_merge_moves_what_a_delete_counts_and_the_college_row() {
        use crate::institute::remove::{OWN, USES};
        let mut merged: Vec<(&str, &str)> = RELATIONS.iter().map(|r| (r.table, r.column)).collect();
        let mut counted: Vec<(&str, &str)> = USES.iter().map(|u| (u.table, u.column)).chain(OWN).collect();
        merged.sort_unstable();
        counted.sort_unstable();
        assert_eq!(merged, counted);
    }
}
