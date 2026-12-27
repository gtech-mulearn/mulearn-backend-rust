//! `mulearn-api` commands besides serving (roles-as-data plan, step 3):
//!
//! - `mulearn-api roles seed [--dry-run]` fills the role columns and the
//!   grant tables from the code table and the capability rows, once;
//! - `mulearn-api roles check` lists where the grant tables differ from the
//!   code and fails when they do.
//!
//! The output names roles by title and counts people: no personal data.

use std::collections::BTreeMap;

use anyhow::bail;
use platform::Core;
use platform::permission::seed::{self, Seed};

/// A command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// `roles seed`; with `--dry-run` it prints the plan and writes nothing.
    RolesSeed {
        /// Print, do not write.
        dry_run: bool,
    },
    /// `roles check`.
    RolesCheck,
}

/// The command `args` (without the program name) ask for; `None` to serve.
///
/// ```
/// use server::cli::{Command, parse};
/// let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
/// assert_eq!(parse(&args(&[])), Ok(None));
/// assert_eq!(parse(&args(&["roles", "seed", "--dry-run"])), Ok(Some(Command::RolesSeed { dry_run: true })));
/// assert_eq!(parse(&args(&["roles", "check"])), Ok(Some(Command::RolesCheck)));
/// assert!(parse(&args(&["roles"])).is_err());
/// ```
///
/// # Errors
/// An unknown command, with the usage.
pub fn parse(args: &[String]) -> Result<Option<Command>, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] => Ok(None),
        ["roles", "seed"] => Ok(Some(Command::RolesSeed { dry_run: false })),
        ["roles", "seed", "--dry-run"] => Ok(Some(Command::RolesSeed { dry_run: true })),
        ["roles", "check"] => Ok(Some(Command::RolesCheck)),
        _ => Err(format!("unknown command {words:?}; usage: mulearn-api [roles seed [--dry-run] | roles check]")),
    }
}

/// Runs `command` against `core`'s database and returns what it printed.
///
/// # Errors
/// A failed read or write; for `seed`, grant tables that are already filled;
/// for `check`, any difference.
pub async fn run(command: Command, core: &Core) -> anyhow::Result<String> {
    let mut conn = core.pool.acquire().await?;
    match command {
        Command::RolesSeed { dry_run } => {
            let inputs = seed::read(&mut conn).await?;
            let plan = seed::plan(&inputs);
            let mut out = describe(&plan);
            if dry_run {
                out.push("dry run: nothing written".to_owned());
                return Ok(lines(&out));
            }
            let actor = system_account(core, &mut conn).await?;
            match seed::apply(&core.pool, &plan, actor.as_deref()).await? {
                Ok(done) => {
                    core.permissions.grants_changed().await;
                    out.push(format!(
                        "written: {} roles, {} links, {} role grants, {} direct grants",
                        done.roles, done.links, done.role_grants, done.user_grants
                    ));
                    Ok(lines(&out))
                }
                Err(existing) => bail!(
                    "role_grant already holds {existing} rows: the seed is a first fill. Run `mulearn-api roles check` \
                     to compare the tables with the code."
                ),
            }
        }
        Command::RolesCheck => {
            let found = seed::compare(&mut conn).await?;
            let titles: BTreeMap<String, String> =
                sqlx::query_as("SELECT id, title FROM role").fetch_all(&mut *conn).await?.into_iter().collect();
            let name = |id: &String| titles.get(id).cloned().unwrap_or_else(|| id.clone());
            let mut out: Vec<String> = Vec::new();
            for ((role, permission), rule) in &found.roles_missing {
                out.push(format!("missing: {} holds {permission} ({rule}) in the code", name(role)));
            }
            for ((role, permission), rule) in &found.roles_extra {
                out.push(format!("extra: {} holds {permission} ({rule}) in role_grant only", name(role)));
            }
            out.push(format!(
                "direct grants: {} missing, {} extra",
                found.users_missing.len(),
                found.users_extra.len()
            ));
            if found.is_empty() {
                out.push("the grant tables equal the code".to_owned());
                Ok(lines(&out))
            } else {
                out.push("the grant tables differ from the code".to_owned());
                bail!("{}", lines(&out))
            }
        }
    }
}

/// The system account the seed's rows are stamped with: `SYSTEM_ADMIN_ID`
/// when that user exists (the grant tables' `created_by` is a foreign key),
/// else nobody.
async fn system_account(core: &Core, conn: &mut sqlx::MySqlConnection) -> sqlx::Result<Option<String>> {
    let Some(id) = core.settings.system_admin_id.as_deref() else { return Ok(None) };
    sqlx::query_scalar("SELECT id FROM user WHERE id = ?").bind(id).fetch_optional(conn).await
}

/// `out` as printed: one line each.
fn lines(out: &[String]) -> String {
    let mut text = out.join("\n");
    text.push('\n');
    text
}

/// The plan in a few lines.
fn describe(plan: &Seed) -> Vec<String> {
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for fill in &plan.roles {
        *kinds.entry(fill.kind.name()).or_default() += 1;
    }
    let mut out = vec![format!(
        "roles to fill: {} ({kinds:?}); links to scope: {}; role grants: {}; direct grants: {}",
        plan.roles.len(),
        plan.link_igs.len(),
        plan.grants.roles.len(),
        plan.grants.users.len()
    )];
    for (kind, count) in &plan.grants.unread {
        out.push(format!("not granted: {count} rows of the {kind} capability, which no rule reads (plan, D9)"));
    }
    for title in &plan.grants.missing_titles {
        out.push(format!("no role titled {title:?}: its grants are skipped"));
    }
    out
}
