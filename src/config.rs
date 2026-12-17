//! The settings the bot reads from its environment: a local `.env` in development, the host's secrets in
//! production. Parsing is a plain function over a lookup, so tests pass values in instead of setting env vars.

use std::fmt;

/// The health check's port when `HEALTH_PORT` isn't set.
pub const DEFAULT_HEALTH_PORT: u16 = 8080;

/// What the bot needs to start.
#[derive(Clone, PartialEq, Eq)]
pub struct Config {
    /// The bot token (`DISCORD_TOKEN`). Never printed: see the `Debug` impl.
    pub token: String,
    /// A test server (`DEV_GUILD_ID`). When set, commands register there and show up at once; when not, they
    /// register globally, which can take a while to reach every server.
    pub dev_guild: Option<u64>,
    /// The port of the health check (`HEALTH_PORT`, default 8080): see `src/health.rs`.
    pub health_port: u16,
}

/// Why the settings couldn't be read. The messages never include the token.
#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    MissingToken,
    BadGuildId(String),
    BadHealthPort(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingToken => write!(
                f,
                "DISCORD_TOKEN is not set. Put it in a .env file (see .env.example) or in the host's secrets."
            ),
            Self::BadGuildId(raw) => {
                write!(f, "DEV_GUILD_ID must be a server ID (a positive number), not {raw:?}.")
            }
            Self::BadHealthPort(raw) => write!(f, "HEALTH_PORT must be a port number (1 to 65535), not {raw:?}."),
        }
    }
}

impl std::error::Error for ConfigError {}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("token", &"<redacted>")
            .field("dev_guild", &self.dev_guild)
            .field("health_port", &self.health_port)
            .finish()
    }
}

impl Config {
    /// Reads the settings through `get`, which returns a variable's value if it is set.
    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        // Blank counts as unset: `.env.example` ships with empty values.
        let read = |name: &str| get(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());

        let token = read("DISCORD_TOKEN").ok_or(ConfigError::MissingToken)?;
        let dev_guild = match read("DEV_GUILD_ID") {
            None => None,
            Some(raw) => match raw.parse::<u64>() {
                Ok(id) if id != 0 => Some(id),
                _ => return Err(ConfigError::BadGuildId(raw)),
            },
        };
        let health_port = match read("HEALTH_PORT") {
            None => DEFAULT_HEALTH_PORT,
            Some(raw) => match raw.parse::<u16>() {
                Ok(port) if port != 0 => port,
                _ => return Err(ConfigError::BadHealthPort(raw)),
            },
        };
        Ok(Self {
            token,
            dev_guild,
            health_port,
        })
    }

    /// Reads the settings from the process environment.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_vars(|name| std::env::var(name).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name| pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    }

    #[test]
    fn reads_the_token_and_guild() {
        let config = Config::from_vars(vars(&[("DISCORD_TOKEN", "abc"), ("DEV_GUILD_ID", "123")])).unwrap();
        assert_eq!(
            config,
            Config {
                token: "abc".into(),
                dev_guild: Some(123),
                health_port: DEFAULT_HEALTH_PORT,
            }
        );
    }

    #[test]
    fn the_guild_is_optional() {
        let config = Config::from_vars(vars(&[("DISCORD_TOKEN", "abc")])).unwrap();
        assert_eq!(config.dev_guild, None);
    }

    #[test]
    fn a_missing_or_blank_token_is_an_error() {
        assert_eq!(Config::from_vars(vars(&[])), Err(ConfigError::MissingToken));
        assert_eq!(
            Config::from_vars(vars(&[("DISCORD_TOKEN", "  ")])),
            Err(ConfigError::MissingToken)
        );
    }

    #[test]
    fn values_are_trimmed_and_a_blank_guild_is_unset() {
        let config = Config::from_vars(vars(&[("DISCORD_TOKEN", " abc\n"), ("DEV_GUILD_ID", " ")])).unwrap();
        assert_eq!(
            config,
            Config {
                token: "abc".into(),
                dev_guild: None,
                health_port: DEFAULT_HEALTH_PORT,
            }
        );
    }

    #[test]
    fn a_guild_that_is_not_a_positive_number_is_an_error() {
        for bad in ["abc", "-1", "0", "12.5"] {
            let got = Config::from_vars(vars(&[("DISCORD_TOKEN", "abc"), ("DEV_GUILD_ID", bad)]));
            assert_eq!(got, Err(ConfigError::BadGuildId(bad.into())), "DEV_GUILD_ID={bad}");
        }
    }

    #[test]
    fn the_token_is_never_printed() {
        let config = Config {
            token: "secret-token".into(),
            dev_guild: Some(1),
            health_port: 8080,
        };
        assert!(!format!("{config:?}").contains("secret-token"));
        assert!(!ConfigError::MissingToken.to_string().contains("secret-token"));
    }

    #[test]
    fn the_health_port_defaults_to_8080_and_can_be_set() {
        let default = Config::from_vars(vars(&[("DISCORD_TOKEN", "abc")])).unwrap();
        assert_eq!(default.health_port, 8080);
        let set = Config::from_vars(vars(&[("DISCORD_TOKEN", "abc"), ("HEALTH_PORT", " 9000 ")])).unwrap();
        assert_eq!(set.health_port, 9000);
    }

    #[test]
    fn a_health_port_that_is_not_1_to_65535_is_an_error() {
        for bad in ["0", "65536", "-1", "http", "80.5"] {
            let got = Config::from_vars(vars(&[("DISCORD_TOKEN", "abc"), ("HEALTH_PORT", bad)]));
            assert_eq!(got, Err(ConfigError::BadHealthPort(bad.into())), "HEALTH_PORT={bad}");
        }
    }
}
