//! Settings of the services the `mulearn-worker` jobs call on Django's
//! behalf (wave 5c): the mail server (Django's `EMAIL_*` and `FROM_MAIL`,
//! settings.py:327-333) and the Discord bot `onboard_user` joins users with
//! (`mu_celery/task.py`: `DISCORD_GUILD_ID`, `DISCORD_BOT_TOKEN`). Read with
//! [`super::Settings`], so the API and the worker share one `.env`.

use anyhow::Result;

use super::{Secret, Vars};

/// Django's SMTP settings.
#[derive(Debug, Clone)]
pub struct Smtp {
    /// `EMAIL_HOST`.
    pub host: String,
    /// `EMAIL_PORT` (Django's default 25).
    pub port: u16,
    /// `EMAIL_USE_TLS`: STARTTLS after connecting.
    pub starttls: bool,
    /// `EMAIL_USE_SSL`: TLS from the first byte.
    pub ssl: bool,
    /// `EMAIL_HOST_USER` and `EMAIL_HOST_PASSWORD`, when the user is set.
    pub login: Option<(String, Secret)>,
    /// `FROM_MAIL`, the sender of every mail.
    pub from: String,
}

/// The Discord bot of `onboard_user`.
#[derive(Debug, Clone)]
pub struct DiscordBot {
    /// `DISCORD_GUILD_ID`: the server users join.
    pub guild_id: String,
    /// `DISCORD_BOT_TOKEN`.
    pub token: Secret,
}

/// The mail server, when `EMAIL_HOST` and `FROM_MAIL` are both set.
///
/// `EMAIL_USE_TLS` and `EMAIL_USE_SSL` are booleans as python-decouple casts
/// them (Django reads `EMAIL_USE_TLS` uncast, so its text "False" counted as
/// true). Both set is refused, as Django's mail backend refuses it.
pub(super) fn smtp<F: Fn(&str) -> Option<String>>(v: &Vars<F>) -> Result<Option<Smtp>> {
    let starttls = v.decouple_bool("EMAIL_USE_TLS", false)?;
    let ssl = v.decouple_bool("EMAIL_USE_SSL", false)?;
    anyhow::ensure!(!(starttls && ssl), "EMAIL_USE_TLS and EMAIL_USE_SSL are mutually exclusive");
    let port = v.parse_or("EMAIL_PORT", 25)?;
    let (Some(host), Some(from)) = (v.non_empty("EMAIL_HOST"), v.non_empty("FROM_MAIL")) else { return Ok(None) };
    let login = v.non_empty("EMAIL_HOST_USER").map(|user| (user, Secret(v.var_or("EMAIL_HOST_PASSWORD", ""))));
    Ok(Some(Smtp { host, port, starttls, ssl, login, from }))
}

/// The Discord bot, when `DISCORD_GUILD_ID` and `DISCORD_BOT_TOKEN` are set.
pub(super) fn discord_bot<F: Fn(&str) -> Option<String>>(v: &Vars<F>) -> Option<DiscordBot> {
    let guild_id = v.non_empty("DISCORD_GUILD_ID")?;
    Some(DiscordBot { guild_id, token: Secret(v.non_empty("DISCORD_BOT_TOKEN")?) })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> Vars<impl Fn(&str) -> Option<String>> {
        let map: HashMap<String, String> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
        Vars(move |k: &str| map.get(k).cloned())
    }

    #[test]
    fn smtp_needs_a_host_and_a_sender() {
        assert!(smtp(&vars(&[("EMAIL_HOST", "smtp.x")])).unwrap().is_none());
        assert!(smtp(&vars(&[("FROM_MAIL", "a@x.org")])).unwrap().is_none());
        let s = smtp(&vars(&[("EMAIL_HOST", "smtp.x"), ("FROM_MAIL", "a@x.org")])).unwrap().unwrap();
        assert_eq!((s.host.as_str(), s.port, s.starttls, s.ssl, s.login.is_none()), ("smtp.x", 25, false, false, true));
        let s = smtp(&vars(&[
            ("EMAIL_HOST", "smtp.x"),
            ("FROM_MAIL", "a@x.org"),
            ("EMAIL_PORT", "587"),
            ("EMAIL_USE_TLS", "True"),
            ("EMAIL_HOST_USER", "u"),
            ("EMAIL_HOST_PASSWORD", "p"),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!((s.port, s.starttls, s.ssl), (587, true, false));
        let (user, password) = s.login.unwrap();
        assert_eq!((user.as_str(), password.expose()), ("u", "p"));
    }

    #[test]
    fn smtp_refuses_bad_values() {
        let both = [("EMAIL_HOST", "h"), ("FROM_MAIL", "f"), ("EMAIL_USE_TLS", "1"), ("EMAIL_USE_SSL", "1")];
        assert!(smtp(&vars(&both)).is_err());
        assert!(smtp(&vars(&[("EMAIL_PORT", "smtp")])).is_err());
        assert!(smtp(&vars(&[("EMAIL_USE_TLS", "False")])).unwrap().is_none(), "False is false");
    }

    #[test]
    fn the_bot_needs_both_values() {
        assert!(discord_bot(&vars(&[("DISCORD_GUILD_ID", "g")])).is_none());
        assert!(discord_bot(&vars(&[("DISCORD_BOT_TOKEN", "t")])).is_none());
        let bot = discord_bot(&vars(&[("DISCORD_GUILD_ID", "g"), ("DISCORD_BOT_TOKEN", "t")])).unwrap();
        assert_eq!((bot.guild_id.as_str(), bot.token.expose()), ("g", "t"));
        assert_eq!(format!("{bot:?}"), r#"DiscordBot { guild_id: "g", token: <redacted> }"#);
    }
}
