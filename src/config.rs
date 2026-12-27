//! The settings the bot reads from its environment: a local `.env` in development, the host's secrets in
//! production. Parsing is a plain function over a lookup, so tests pass values in instead of setting env vars.

use std::fmt;

use crate::ai::trial::Limits;

/// The health check's port when `HEALTH_PORT` isn't set.
pub const DEFAULT_HEALTH_PORT: u16 = 8080;

/// The SQLite file when `DATABASE_PATH` isn't set: `bot.db` in the working folder (git ignores `*.db`).
pub const DEFAULT_DATABASE_PATH: &str = "bot.db";
/// The Gemini model the bot uses unless `GEMINI_MODEL` says otherwise: stable, on the free tier, and fast. Measured
/// Dec 16 with the real personality: about 2 s a reply, where gemini-3.6-flash took 24 to 170 s on the free tier,
/// even with thinking off.
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-3.5-flash-lite";

/// The model on Venice unless `VENICE_MODEL` says otherwise.
pub const DEFAULT_VENICE_MODEL: &str = "claude-sonnet-5-6";
/// The model that draws unless `VENICE_IMAGE_MODEL` says otherwise.
pub const DEFAULT_VENICE_IMAGE_MODEL: &str = "muse-image-2";
/// What the bot spends on Venice in a day at most unless `VENICE_DAILY_USD` says otherwise.
pub const DEFAULT_VENICE_DAILY_USD: f64 = 8.5;

/// The program that finds music on YouTube when `YTDLP` isn't set.
pub const DEFAULT_YTDLP: &str = "yt-dlp";

/// What the bot needs to start.
#[derive(Clone, PartialEq)]
pub struct Config {
    /// The bot token (`DISCORD_TOKEN`). Never printed: see the `Debug` impl.
    pub token: String,
    /// A test server (`DEV_GUILD_ID`). When set, commands register there and show up at once; when not, they
    /// register globally, which can take a while to reach every server.
    pub dev_guild: Option<u64>,
    /// The port of the health check (`HEALTH_PORT`, default 8080): see `src/health.rs`.
    pub health_port: u16,
    /// The SQLite file (`DATABASE_PATH`, default `bot.db`): see `src/db/`.
    pub database_path: String,
    /// Gemini, for `/chat`. `None` when `GEMINI_API_KEY` is unset: the bot still runs, and `/chat` says so.
    pub gemini: Option<GeminiConfig>,
    /// Venice, asked before Gemini for as long as it lasts (`src/ai/trial.rs`). `None` when `VENICE_API_KEY` is unset.
    pub venice: Option<VeniceConfig>,
    /// The `yt-dlp` command, split at spaces (`YTDLP`, default `yt-dlp`): see `src/music/`. Without the program
    /// the bot still runs, and `/play` says so.
    pub ytdlp: Vec<String>,
    /// A folder whose `eq.txt` and `duck.txt` are followed as they change (`TUNING_DIR`), for a test bot. Unset: the
    /// ones built in.
    pub tuning_dir: Option<String>,
    /// `SERPAPI_KEY`, for Google Images (`src/images/`). Never printed. Unset: pictures come from Openverse.
    pub serpapi_key: Option<String>,
}

/// Settings for Gemini's free tier.
#[derive(Clone, PartialEq, Eq)]
pub struct GeminiConfig {
    /// `GEMINI_API_KEY`. Never printed.
    pub api_key: String,
    /// `GEMINI_MODEL`, or [`DEFAULT_GEMINI_MODEL`].
    pub model: String,
    /// `GEMINI_DAILY_LIMIT`: the bot stops by itself after this many requests in a Pacific day. Unset: it goes
    /// until Gemini says the quota is used up.
    pub daily_limit: Option<u32>,
}

/// Settings for Venice.
#[derive(Clone, PartialEq)]
pub struct VeniceConfig {
    /// `VENICE_API_KEY`. Never printed.
    pub api_key: String,
    /// `VENICE_MODEL`, or [`DEFAULT_VENICE_MODEL`].
    pub model: String,
    /// `VENICE_IMAGE_MODEL`, or [`DEFAULT_VENICE_IMAGE_MODEL`].
    pub artist: String,
    /// `VENICE_UNTIL` (the first day without it) and `VENICE_DAILY_USD`.
    pub limits: Limits,
}

/// Why the settings couldn't be read. The messages never include a secret.
#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    MissingToken,
    /// The token isn't three dot-separated parts, so it's some other value from the developer portal.
    TokenLooksWrong,
    BadGuildId(String),
    BadHealthPort(String),
    BadDailyLimit(String),
    BadVeniceUntil(String),
    BadVeniceDailyUsd(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingToken => write!(
                f,
                "DISCORD_TOKEN is not set. Put it in a .env file (see .env.example) or in the host's secrets."
            ),
            Self::TokenLooksWrong => write!(
                f,
                "DISCORD_TOKEN doesn't look like a bot token (three parts separated by dots). It may be the \
                 OAuth2 Client Secret or the Application ID: in the developer portal, open Bot > Reset Token and \
                 use that."
            ),
            Self::BadGuildId(raw) => write!(f, "DEV_GUILD_ID must be a server ID (a positive number), not {raw:?}."),
            Self::BadDailyLimit(raw) => write!(f, "GEMINI_DAILY_LIMIT must be a positive whole number, not {raw:?}."),
            Self::BadVeniceUntil(raw) => write!(f, "VENICE_UNTIL must be a day like 2027-03-25, not {raw:?}."),
            Self::BadVeniceDailyUsd(raw) => {
                write!(f, "VENICE_DAILY_USD must be a number of dollars above 0, not {raw:?}.")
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
            .field("database_path", &self.database_path)
            .field("gemini", &self.gemini)
            .field("venice", &self.venice)
            .field("ytdlp", &self.ytdlp)
            .field("tuning_dir", &self.tuning_dir)
            .field("serpapi_key", &self.serpapi_key.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl fmt::Debug for GeminiConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeminiConfig")
            .field("api_key", &"<redacted>")
            .field("model", &self.model)
            .field("daily_limit", &self.daily_limit)
            .finish()
    }
}

impl fmt::Debug for VeniceConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VeniceConfig")
            .field("api_key", &"<redacted>")
            .field("model", &self.model)
            .field("artist", &self.artist)
            .field("limits", &self.limits)
            .finish()
    }
}

/// A positive number, or the error `bad` builds from the raw text.
fn positive<T: std::str::FromStr + PartialEq + Default>(
    raw: String,
    bad: fn(String) -> ConfigError,
) -> Result<T, ConfigError> {
    match raw.parse::<T>() {
        Ok(n) if n != T::default() => Ok(n),
        _ => Err(bad(raw)),
    }
}

impl Config {
    /// Reads the settings through `get`, which returns a variable's value if it is set.
    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        // Blank counts as unset: `.env.example` ships with empty values.
        let read = |name: &str| get(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());

        let token = read("DISCORD_TOKEN").ok_or(ConfigError::MissingToken)?;
        // A bot token is three base64 parts joined by dots; the portal's other values (Client Secret, Application
        // ID, Public Key) have none, and Discord only answers them with "invalid authentication".
        if token.split('.').count() != 3 || token.split('.').any(str::is_empty) {
            return Err(ConfigError::TokenLooksWrong);
        }
        let dev_guild = read("DEV_GUILD_ID")
            .map(|raw| positive(raw, ConfigError::BadGuildId))
            .transpose()?;

        let gemini = match read("GEMINI_API_KEY") {
            None => None,
            Some(api_key) => Some(GeminiConfig {
                api_key,
                model: read("GEMINI_MODEL").unwrap_or_else(|| DEFAULT_GEMINI_MODEL.to_owned()),
                daily_limit: read("GEMINI_DAILY_LIMIT")
                    .map(|raw| positive(raw, ConfigError::BadDailyLimit))
                    .transpose()?,
            }),
        };
        let venice = match read("VENICE_API_KEY") {
            None => None,
            Some(api_key) => Some(VeniceConfig {
                api_key,
                model: read("VENICE_MODEL").unwrap_or_else(|| DEFAULT_VENICE_MODEL.to_owned()),
                artist: read("VENICE_IMAGE_MODEL").unwrap_or_else(|| DEFAULT_VENICE_IMAGE_MODEL.to_owned()),
                limits: Limits {
                    until: read("VENICE_UNTIL")
                        .map(|raw| raw.parse().map_err(|_| ConfigError::BadVeniceUntil(raw)))
                        .transpose()?,
                    daily_usd: match read("VENICE_DAILY_USD") {
                        None => DEFAULT_VENICE_DAILY_USD,
                        Some(raw) => match raw.parse::<f64>() {
                            Ok(usd) if usd > 0.0 && usd.is_finite() => usd,
                            _ => return Err(ConfigError::BadVeniceDailyUsd(raw)),
                        },
                    },
                },
            }),
        };
        let health_port = match read("HEALTH_PORT") {
            None => DEFAULT_HEALTH_PORT,
            Some(raw) => match raw.parse::<u16>() {
                Ok(port) if port != 0 => port,
                _ => return Err(ConfigError::BadHealthPort(raw)),
            },
        };
        let database_path = read("DATABASE_PATH").unwrap_or_else(|| DEFAULT_DATABASE_PATH.into());
        let ytdlp = read("YTDLP").unwrap_or_else(|| DEFAULT_YTDLP.into());
        Ok(Self {
            token,
            dev_guild,
            health_port,
            database_path,
            gemini,
            venice,
            ytdlp: ytdlp.split_whitespace().map(str::to_owned).collect(),
            tuning_dir: read("TUNING_DIR"),
            serpapi_key: read("SERPAPI_KEY"),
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

    /// Shaped like a bot token; not a real one.
    const TOKEN: &str = "abc.def.ghi";

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        move |name| pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
    }

    #[test]
    fn reads_the_token_and_guild() {
        let config = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN), ("DEV_GUILD_ID", "123")])).unwrap();
        assert_eq!(
            config,
            Config {
                token: TOKEN.into(),
                dev_guild: Some(123),
                gemini: None,
                venice: None,
                health_port: DEFAULT_HEALTH_PORT,
                database_path: DEFAULT_DATABASE_PATH.into(),
                ytdlp: vec!["yt-dlp".into()],
                tuning_dir: None,
                serpapi_key: None,
            }
        );
    }

    #[test]
    fn the_ytdlp_command_may_have_arguments() {
        let config = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN), ("YTDLP", "python3 -m yt_dlp")])).unwrap();
        assert_eq!(config.ytdlp, ["python3", "-m", "yt_dlp"]);
    }

    #[test]
    fn the_guild_is_optional() {
        let config = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN)])).unwrap();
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
    fn a_token_that_is_not_three_dotted_parts_is_caught() {
        // The Client Secret (32 characters, no dots) is the usual mix-up; then an Application ID, and broken pastes.
        for bad in [
            "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6",
            "123456789012345678",
            "abc.def",
            "abc..ghi",
            "a.b.c.d",
        ] {
            assert_eq!(
                Config::from_vars(vars(&[("DISCORD_TOKEN", bad)])),
                Err(ConfigError::TokenLooksWrong),
                "{bad}"
            );
        }
    }

    #[test]
    fn values_are_trimmed_and_a_blank_guild_is_unset() {
        let config = Config::from_vars(vars(&[("DISCORD_TOKEN", " abc.def.ghi\n"), ("DEV_GUILD_ID", " ")])).unwrap();
        assert_eq!(
            config,
            Config {
                token: TOKEN.into(),
                dev_guild: None,
                gemini: None,
                venice: None,
                health_port: DEFAULT_HEALTH_PORT,
                database_path: DEFAULT_DATABASE_PATH.into(),
                ytdlp: vec![DEFAULT_YTDLP.into()],
                tuning_dir: None,
                serpapi_key: None,
            }
        );
    }

    #[test]
    fn a_guild_that_is_not_a_positive_number_is_an_error() {
        for bad in ["abc", "-1", "0", "12.5"] {
            let got = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN), ("DEV_GUILD_ID", bad)]));
            assert_eq!(got, Err(ConfigError::BadGuildId(bad.into())), "DEV_GUILD_ID={bad}");
        }
    }

    #[test]
    fn gemini_is_off_without_a_key() {
        let config = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN), ("GEMINI_MODEL", "x")])).unwrap();
        assert_eq!(config.gemini, None);
    }

    #[test]
    fn gemini_takes_the_default_model_and_no_limit() {
        let config = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN), ("GEMINI_API_KEY", "key")])).unwrap();
        assert_eq!(
            config.gemini,
            Some(GeminiConfig {
                api_key: "key".into(),
                model: DEFAULT_GEMINI_MODEL.into(),
                daily_limit: None
            })
        );
    }

    #[test]
    fn gemini_reads_its_model_and_daily_limit() {
        let config = Config::from_vars(vars(&[
            ("DISCORD_TOKEN", TOKEN),
            ("GEMINI_API_KEY", "key"),
            ("GEMINI_MODEL", "gemini-3.8-flash"),
            ("GEMINI_DAILY_LIMIT", "200"),
        ]))
        .unwrap();
        let gemini = config.gemini.unwrap();
        assert_eq!(
            (gemini.model.as_str(), gemini.daily_limit),
            ("gemini-3.8-flash", Some(200))
        );
    }

    #[test]
    fn a_daily_limit_that_is_not_a_positive_number_is_an_error() {
        for bad in ["abc", "-5", "0", "1.5"] {
            let got = Config::from_vars(vars(&[
                ("DISCORD_TOKEN", TOKEN),
                ("GEMINI_API_KEY", "key"),
                ("GEMINI_DAILY_LIMIT", bad),
            ]));
            assert_eq!(
                got,
                Err(ConfigError::BadDailyLimit(bad.into())),
                "GEMINI_DAILY_LIMIT={bad}"
            );
        }
    }

    #[test]
    fn venice_is_off_without_a_key_and_has_a_budget_with_one() {
        let read = |more: &[(&str, &str)]| {
            let all = [&[("DISCORD_TOKEN", TOKEN)], more].concat();
            Config::from_vars(vars(&all)).map(|config| config.venice)
        };
        assert_eq!(read(&[("VENICE_MODEL", "x"), ("VENICE_UNTIL", "2027-03-25")]), Ok(None));
        let plain = read(&[("VENICE_API_KEY", "key")]).unwrap().unwrap();
        assert_eq!(
            (plain.model.as_str(), plain.artist.as_str()),
            (DEFAULT_VENICE_MODEL, DEFAULT_VENICE_IMAGE_MODEL)
        );
        assert_eq!(
            (plain.limits.until, plain.limits.daily_usd),
            (None, DEFAULT_VENICE_DAILY_USD)
        );
        let set = [
            ("VENICE_API_KEY", "key"),
            ("VENICE_UNTIL", "2027-03-25"),
            ("VENICE_DAILY_USD", "2.5"),
        ];
        let limits = read(&set).unwrap().unwrap().limits;
        assert_eq!(
            (limits.until, limits.daily_usd),
            (Some("2027-03-25".parse().unwrap()), 2.5)
        );
        for bad in ["0", "-1", "lots", "inf", "NaN"] {
            let got = read(&[("VENICE_API_KEY", "key"), ("VENICE_DAILY_USD", bad)]);
            assert_eq!(got, Err(ConfigError::BadVeniceDailyUsd(bad.into())));
        }
        let got = read(&[("VENICE_API_KEY", "key"), ("VENICE_UNTIL", "March 25")]);
        assert_eq!(got, Err(ConfigError::BadVeniceUntil("March 25".into())));
    }

    #[test]
    fn secrets_are_never_printed() {
        let config = Config {
            token: "secret-token".into(),
            dev_guild: Some(1),
            health_port: 8080,
            database_path: "bot.db".into(),
            ytdlp: vec![DEFAULT_YTDLP.into()],
            tuning_dir: None,
            serpapi_key: Some("serpapi-secret".into()),
            gemini: Some(GeminiConfig {
                api_key: "secret-key".into(),
                model: "m".into(),
                daily_limit: None,
            }),
            venice: Some(VeniceConfig {
                api_key: "venice-secret".into(),
                model: "m".into(),
                artist: "a".into(),
                limits: Limits {
                    until: None,
                    daily_usd: 1.0,
                },
            }),
        };
        let printed = format!("{config:?}");
        assert!(
            !printed.contains("secret-token") && !printed.contains("secret-key"),
            "{printed}"
        );
        assert!(!printed.contains("serpapi-secret"), "{printed}");
        assert!(!printed.contains("venice-secret"), "{printed}");
        assert!(!ConfigError::MissingToken.to_string().contains("secret-token"));
    }

    #[test]
    fn the_health_port_defaults_to_8080_and_can_be_set() {
        let default = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN)])).unwrap();
        assert_eq!(default.health_port, 8080);
        let set = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN), ("HEALTH_PORT", " 9000 ")])).unwrap();
        assert_eq!(set.health_port, 9000);
    }

    #[test]
    fn a_health_port_that_is_not_1_to_65535_is_an_error() {
        for bad in ["0", "65536", "-1", "http", "80.5"] {
            let got = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN), ("HEALTH_PORT", bad)]));
            assert_eq!(got, Err(ConfigError::BadHealthPort(bad.into())), "HEALTH_PORT={bad}");
        }
    }

    #[test]
    fn the_database_path_defaults_to_bot_db_and_can_be_set() {
        let default = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN)])).unwrap();
        assert_eq!(default.database_path, "bot.db");
        let set = Config::from_vars(vars(&[("DISCORD_TOKEN", TOKEN), ("DATABASE_PATH", " /data/bot.db ")])).unwrap();
        assert_eq!(set.database_path, "/data/bot.db");
    }
}
