//! The `mulearn-worker` command line: with no arguments it serves; `run
//! <job> [--dry-run]` runs one scheduled job once and exits, as `python
//! manage.py shell -c "task()"` did for an operator.

use anyhow::bail;

use crate::jobs::sweep::{Counts, Mode};

/// What the binary was asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Serve the broker list and start the enabled scheduled jobs.
    Serve,
    /// Run one scheduled job once.
    Once {
        /// The job's task name.
        job: String,
        /// Apply, or roll back and only count.
        mode: Mode,
    },
}

/// The usage line printed on a bad command line.
pub const USAGE: &str = "usage: mulearn-worker [run <job> [--dry-run]]";

impl Command {
    /// Reads the arguments after the program name.
    ///
    /// ```
    /// use worker::cli::Command;
    /// use worker::jobs::sweep::Mode;
    /// assert_eq!(Command::parse(Vec::<String>::new()).unwrap(), Command::Serve);
    /// let once = Command::parse(["run", "a.b", "--dry-run"].map(String::from)).unwrap();
    /// assert_eq!(once, Command::Once { job: "a.b".into(), mode: Mode::DryRun });
    /// assert!(Command::parse(["serve"].map(String::from)).is_err());
    /// ```
    ///
    /// # Errors
    /// Anything else, with [`USAGE`].
    pub fn parse(args: impl IntoIterator<Item = String>) -> anyhow::Result<Self> {
        let args: Vec<String> = args.into_iter().collect();
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        Ok(match words.as_slice() {
            [] => Self::Serve,
            ["run", job] if !job.starts_with('-') => Self::Once { job: (*job).to_owned(), mode: Mode::Apply },
            ["run", job, "--dry-run"] if !job.starts_with('-') => {
                Self::Once { job: (*job).to_owned(), mode: Mode::DryRun }
            }
            _ => bail!("{USAGE}"),
        })
    }
}

/// The line `run` prints when the job finishes.
///
/// ```
/// use worker::cli::report;
/// use worker::jobs::sweep::{Counts, Mode};
/// let mut counts = Counts::default();
/// counts.add("expired", 2u64);
/// assert_eq!(report("a.b", Mode::DryRun, &counts), "a.b (dry run, nothing kept): expired=2");
/// assert_eq!(report("a.b", Mode::Apply, &Counts::default()), "a.b: nothing");
/// ```
pub fn report(job: &str, mode: Mode, counts: &Counts) -> String {
    match mode {
        Mode::Apply => format!("{job}: {counts}"),
        Mode::DryRun => format!("{job} (dry run, nothing kept): {counts}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> anyhow::Result<Command> {
        Command::parse(words.iter().map(|w| (*w).to_owned()))
    }

    #[test]
    fn the_command_line_takes_serve_or_one_run() {
        assert_eq!(parse(&[]).unwrap(), Command::Serve);
        assert_eq!(parse(&["run", "x.y"]).unwrap(), Command::Once { job: "x.y".into(), mode: Mode::Apply });
        assert_eq!(
            parse(&["run", "x.y", "--dry-run"]).unwrap(),
            Command::Once { job: "x.y".into(), mode: Mode::DryRun }
        );
        for bad in
            [&["run"][..], &["run", "--dry-run"], &["run", "x", "--wet"], &["run", "x", "--dry-run", "y"], &["x"]]
        {
            let err = parse(bad).unwrap_err().to_string();
            assert_eq!(err, USAGE, "{bad:?}");
        }
    }
}
