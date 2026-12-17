//! Self-service roles (#8): a `#roles` channel with "react to get a role" messages.
//!
//! This file is the plain logic and the storage, tested without Discord: parsing what people type, the rules
//! `/addrole` enforces, the messages' text, and the tables. `discord.rs` does the Discord calls and `commands/roles.rs`
//! the slash commands.
//!
//! The rules, from Nathan (Dec 16):
//! - `/roles-setup` (admins) makes `#roles` in the category it's run from, unless a `roles` channel exists.
//! - `/addrole` is for **anyone**, so it only ever **creates** a role, with **no permissions**, mentionable: it's for
//!   @-ing a group, nothing more. It never attaches an existing role, refuses a name the server already has, and
//!   allows [`MAX_ADDS_PER_HOUR`] per person.
//! - Reacting gives the role; removing the reaction takes it away. A message holds at most
//!   [`ROLES_PER_MESSAGE`] roles (Discord's reaction limit), so later roles go in a new message.

pub mod discord;

use rusqlite::{Connection, OptionalExtension, params};

/// Discord allows 20 different reactions on one message.
pub const ROLES_PER_MESSAGE: usize = 20;
/// How many roles one person may create per hour in a server.
pub const MAX_ADDS_PER_HOUR: usize = 3;
/// Discord's limit for a role name.
pub const MAX_NAME_CHARS: usize = 100;
/// The channel `/roles-setup` makes.
pub const CHANNEL_NAME: &str = "roles";

/// The tables, as `src/db/mod.rs` migration 2. Discord IDs (snowflakes) fit in SQLite's signed 64-bit integers.
pub const MIGRATION: &str = "
CREATE TABLE roles_channels (
    guild_id   INTEGER PRIMARY KEY,
    channel_id INTEGER NOT NULL
);
CREATE TABLE roles_messages (
    message_id INTEGER PRIMARY KEY,
    guild_id   INTEGER NOT NULL,
    channel_id INTEGER NOT NULL,
    position   INTEGER NOT NULL      -- 0 is the first message, with the heading
);
CREATE INDEX roles_messages_guild ON roles_messages (guild_id, position);
CREATE TABLE reaction_roles (
    role_id    INTEGER PRIMARY KEY,
    guild_id   INTEGER NOT NULL,
    message_id INTEGER NOT NULL,     -- the roles message its reaction is on
    emoji      TEXT    NOT NULL,     -- as shown: a Unicode emoji, or <:name:id> for a custom one
    emoji_key  TEXT    NOT NULL,     -- for matching reactions: see Emoji::key
    created_by INTEGER NOT NULL,
    created_at INTEGER NOT NULL,     -- Unix seconds
    UNIQUE (guild_id, emoji_key)
);
CREATE INDEX reaction_roles_creator ON reaction_roles (guild_id, created_by, created_at);
";

// --- What people type ----------------------------------------------------------------------------------------------

/// An emoji as typed in `/addrole`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Emoji {
    /// A standard emoji, like 🎮.
    Unicode(String),
    /// A server's own emoji, typed as `<:name:id>` (Discord fills that in when you pick one).
    Custom { name: String, id: u64, animated: bool },
}

impl Emoji {
    /// Parses one emoji. Discord itself is the final judge of a Unicode one: adding the reaction fails if it
    /// isn't an emoji. This only rules out what clearly isn't one (letters, digits, spaces).
    pub fn parse(input: &str) -> Result<Self, &'static str> {
        let text = input.trim();
        if text.is_empty() {
            return Err("give an emoji");
        }
        if let Some(inner) = text.strip_prefix('<').and_then(|t| t.strip_suffix('>')) {
            let (animated, rest) = match inner.strip_prefix("a:") {
                Some(rest) => (true, rest),
                None => (false, inner.strip_prefix(':').ok_or("that isn't an emoji")?),
            };
            let (name, id) = rest.split_once(':').ok_or("that isn't an emoji")?;
            let id: u64 = id.parse().map_err(|_| "that isn't an emoji")?;
            if name.is_empty() || id == 0 {
                return Err("that isn't an emoji");
            }
            return Ok(Self::Custom {
                name: name.to_owned(),
                id,
                animated,
            });
        }
        if text.chars().count() > 16 || text.chars().any(|c| c.is_whitespace() || c.is_ascii_alphanumeric()) {
            return Err("give one emoji, like 🎮 (or pick one of the server's own)");
        }
        Ok(Self::Unicode(text.to_owned()))
    }

    /// What reactions are matched on. Custom emoji by ID (they can be renamed); Unicode ones without the
    /// "emoji style" selector U+FE0F, which keyboards add or leave out inconsistently (❤ vs ❤️).
    pub fn key(&self) -> String {
        match self {
            Self::Custom { id, .. } => format!("c:{id}"),
            Self::Unicode(text) => format!("u:{}", text.replace('\u{FE0F}', "")),
        }
    }

    /// How it's written in a message.
    pub fn display(&self) -> String {
        match self {
            Self::Unicode(text) => text.clone(),
            Self::Custom { name, id, animated } => format!("<{}:{name}:{id}>", if *animated { "a" } else { "" }),
        }
    }
}

/// The named colours `/addrole` offers (its autocomplete). Discord treats colour 0 as "no colour".
pub const COLOURS: &[(&str, u32)] = &[
    ("red", 0xE74C3C),
    ("orange", 0xE67E22),
    ("yellow", 0xF1C40F),
    ("green", 0x2ECC71),
    ("teal", 0x1ABC9C),
    ("blue", 0x3498DB),
    ("navy", 0x34495E),
    ("purple", 0x9B59B6),
    ("pink", 0xE91E63),
    ("brown", 0xA0522D),
    ("grey", 0x95A5A6),
    ("white", 0xFFFFFF),
];

/// A colour name from [`COLOURS`] (any case, "gray" too) or a hex code like `#ff8800`. Returns the RGB value.
pub fn parse_colour(input: &str) -> Result<u32, &'static str> {
    let text = input.trim().to_ascii_lowercase();
    let text = if text == "gray" { "grey".to_owned() } else { text };
    if let Some((_, rgb)) = COLOURS.iter().find(|(name, _)| *name == text) {
        return Ok(*rgb);
    }
    let hex = text.strip_prefix('#').unwrap_or(&text);
    if hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
        let rgb = u32::from_str_radix(hex, 16).map_err(|_| "not a colour")?;
        // 0 means "no colour" to Discord; the nearest real black keeps the person's choice.
        return Ok(if rgb == 0 { 0x010101 } else { rgb });
    }
    Err("pick a colour from the list, or give a hex code like #ff8800")
}

/// Colour names starting with what's been typed so far, for autocomplete.
pub fn colour_suggestions(typed: &str) -> Vec<&'static str> {
    let typed = typed.trim().to_ascii_lowercase();
    COLOURS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| name.starts_with(&typed))
        .collect()
}

/// The role name, trimmed, if it's allowed: 1 to 100 characters, not `everyone` or `here`, and not already a role
/// in the server (any case).
pub fn check_name<'a>(input: &str, existing: impl IntoIterator<Item = &'a str>) -> Result<String, String> {
    let name = input.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("give the role a name".into());
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(format!("role names are at most {MAX_NAME_CHARS} characters"));
    }
    let lower = name.to_lowercase();
    if ["everyone", "@everyone", "here", "@here"].contains(&lower.as_str()) {
        return Err("that name is taken by Discord".into());
    }
    if existing.into_iter().any(|role| role.to_lowercase() == lower) {
        return Err(format!("this server already has a role called **{name}**"));
    }
    Ok(name)
}

/// Whether someone who created `recent` roles in the last hour must wait.
pub fn rate_limited(recent: usize) -> bool {
    recent >= MAX_ADDS_PER_HOUR
}

/// The message `/addrole` sends when something's missing.
pub const ADDROLE_USAGE: &str = "**How to add a role:** `/addrole name:<role name> emoji:<emoji> colour:<optional>`\n\
e.g. `/addrole name:Gamers emoji:🎮 colour:green`. It creates a new role that anyone can mention, and people get it by \
reacting in the roles channel.";

// --- The messages in #roles ----------------------------------------------------------------------------------------

/// One role as listed in a message: its emoji as shown, and its ID (shown as a role mention).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub emoji: String,
    pub role_id: u64,
}

/// The text of roles message number `position` (0 has the heading). Role mentions are written as `<@&id>`; the
/// bot sends them with mentions turned off, so editing the list never pings anyone.
pub fn render(position: usize, roles: &[Listed]) -> String {
    let mut text = String::new();
    if position == 0 {
        text.push_str(
            "## React to get a role\nReact below with a role's emoji to get it, and remove your reaction to drop it. \
             Anyone can add a role with `/addrole`.\n",
        );
        if roles.is_empty() {
            text.push_str("\nNo roles yet.");
        }
    }
    for role in roles {
        text.push_str(&format!("\n{} <@&{}>", role.emoji, role.role_id));
    }
    text
}

/// Which roles message a new role goes in: the first, in order, that has room. `None` means post a new one.
pub fn message_with_room(messages: &[(u64, usize)]) -> Option<u64> {
    messages
        .iter()
        .find(|(_, count)| *count < ROLES_PER_MESSAGE)
        .map(|(id, _)| *id)
}

// --- Storage (all through Db::call) --------------------------------------------------------------------------------

/// A role `/addrole` made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReactionRole {
    pub role_id: u64,
    pub guild_id: u64,
    pub message_id: u64,
    pub emoji: String,
}

fn id(v: u64) -> i64 {
    v as i64
}

fn uid(v: i64) -> u64 {
    v as u64
}

pub fn channel(conn: &Connection, guild_id: u64) -> rusqlite::Result<Option<u64>> {
    conn.query_row(
        "SELECT channel_id FROM roles_channels WHERE guild_id = ?1",
        [id(guild_id)],
        |r| r.get::<_, i64>(0).map(uid),
    )
    .optional()
}

pub fn is_roles_channel(conn: &Connection, channel_id: u64) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM roles_channels WHERE channel_id = ?1)",
        [id(channel_id)],
        |r| r.get(0),
    )
}

/// Records a new roles channel for the guild, forgetting the old one's messages (its roles are kept: `/roles-setup`
/// posts them again).
pub fn set_channel(conn: &mut Connection, guild_id: u64, channel_id: u64) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM roles_messages WHERE guild_id = ?1", [id(guild_id)])?;
    tx.execute(
        "INSERT INTO roles_channels (guild_id, channel_id) VALUES (?1, ?2)
         ON CONFLICT (guild_id) DO UPDATE SET channel_id = excluded.channel_id",
        params![id(guild_id), id(channel_id)],
    )?;
    tx.commit()
}

/// Forgets a deleted roles channel and its messages (the roles stay, for the next `/roles-setup`).
pub fn forget_channel(conn: &mut Connection, channel_id: u64) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM roles_messages WHERE channel_id = ?1", [id(channel_id)])?;
    tx.execute("DELETE FROM roles_channels WHERE channel_id = ?1", [id(channel_id)])?;
    tx.commit()
}

pub fn add_message(conn: &Connection, guild_id: u64, channel_id: u64, message_id: u64) -> rusqlite::Result<usize> {
    let position: i64 = conn.query_row(
        "SELECT COUNT(*) FROM roles_messages WHERE guild_id = ?1",
        [id(guild_id)],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO roles_messages (message_id, guild_id, channel_id, position) VALUES (?1, ?2, ?3, ?4)",
        params![id(message_id), id(guild_id), id(channel_id), position],
    )?;
    Ok(position as usize)
}

/// The guild's roles messages in order, each with how many roles it holds.
pub fn messages(conn: &Connection, guild_id: u64) -> rusqlite::Result<Vec<(u64, usize)>> {
    let mut stmt = conn.prepare(
        "SELECT m.message_id, (SELECT COUNT(*) FROM reaction_roles r WHERE r.message_id = m.message_id)
         FROM roles_messages m WHERE m.guild_id = ?1 ORDER BY m.position",
    )?;
    stmt.query_map([id(guild_id)], |r| Ok((uid(r.get(0)?), r.get::<_, i64>(1)? as usize)))?
        .collect()
}

/// A roles message's position and the roles on it, in the order they were added.
pub fn message_roles(conn: &Connection, message_id: u64) -> rusqlite::Result<Option<(usize, Vec<Listed>)>> {
    let Some(position) = conn
        .query_row(
            "SELECT position FROM roles_messages WHERE message_id = ?1",
            [id(message_id)],
            |r| r.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let mut stmt =
        conn.prepare("SELECT emoji, role_id FROM reaction_roles WHERE message_id = ?1 ORDER BY created_at, rowid")?;
    let roles = stmt
        .query_map([id(message_id)], |r| {
            Ok(Listed {
                emoji: r.get(0)?,
                role_id: uid(r.get(1)?),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Some((position as usize, roles)))
}

/// How many roles `user_id` created in the guild since `since` (Unix seconds).
pub fn created_since(conn: &Connection, guild_id: u64, user_id: u64, since: i64) -> rusqlite::Result<usize> {
    conn.query_row(
        "SELECT COUNT(*) FROM reaction_roles WHERE guild_id = ?1 AND created_by = ?2 AND created_at > ?3",
        params![id(guild_id), id(user_id), since],
        |r| r.get::<_, i64>(0).map(|n| n as usize),
    )
}

pub fn emoji_taken(conn: &Connection, guild_id: u64, key: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM reaction_roles WHERE guild_id = ?1 AND emoji_key = ?2)",
        params![id(guild_id), key],
        |r| r.get(0),
    )
}

/// Pending reservations older than this are from a run that stopped halfway (a crash or restart): they're cleared.
pub const STALE_RESERVATION_SECS: i64 = 600;

/// The outcome of [`reserve`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reserved {
    /// The slot is held under this placeholder ID until [`confirm`] or [`cancel`].
    Held(i64),
    EmojiTaken,
    RateLimited,
}

/// Checks the emoji and the hourly limit **and** holds the slot, in one transaction. `Db::call` runs one call at a
/// time, so two `/addrole`s at once can't both pass: the second sees the first's reservation. A reservation is a row
/// with a negative placeholder role ID and no message (so it's never listed or matched by a reaction).
pub fn reserve(
    conn: &mut Connection,
    guild_id: u64,
    user_id: u64,
    emoji: &Emoji,
    now: i64,
) -> rusqlite::Result<Reserved> {
    let tx = conn.transaction()?;
    tx.execute(
        "DELETE FROM reaction_roles WHERE role_id < 0 AND created_at <= ?1",
        [now - STALE_RESERVATION_SECS],
    )?;
    if emoji_taken(&tx, guild_id, &emoji.key())? {
        return Ok(Reserved::EmojiTaken);
    }
    if rate_limited(created_since(&tx, guild_id, user_id, now - 3600)?) {
        return Ok(Reserved::RateLimited);
    }
    let placeholder: i64 = tx.query_row(
        "SELECT MIN(COALESCE((SELECT MIN(role_id) FROM reaction_roles WHERE role_id < 0), 0), 0) - 1",
        [],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO reaction_roles (role_id, guild_id, message_id, emoji, emoji_key, created_by, created_at)
         VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6)",
        params![
            placeholder,
            id(guild_id),
            emoji.display(),
            emoji.key(),
            id(user_id),
            now
        ],
    )?;
    tx.commit()?;
    Ok(Reserved::Held(placeholder))
}

/// Turns a reservation into the real role, on its message.
pub fn confirm(conn: &Connection, placeholder: i64, role_id: u64, message_id: u64) -> rusqlite::Result<bool> {
    let changed = conn.execute(
        "UPDATE reaction_roles SET role_id = ?2, message_id = ?3 WHERE role_id = ?1",
        params![placeholder, id(role_id), id(message_id)],
    )?;
    Ok(changed == 1)
}

/// Gives up a reservation (creating the role failed).
pub fn cancel(conn: &Connection, placeholder: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM reaction_roles WHERE role_id = ?1 AND role_id < 0",
        [placeholder],
    )?;
    Ok(())
}

/// Every roles channel, for the in-memory list the message handler checks.
pub fn all_channels(conn: &Connection) -> rusqlite::Result<Vec<u64>> {
    let mut stmt = conn.prepare("SELECT channel_id FROM roles_channels")?;
    stmt.query_map([], |r| r.get::<_, i64>(0).map(uid))?.collect()
}

/// A finished role row, written in one go (tests; real roles go through [`reserve`] and [`confirm`]).
#[cfg(test)]
pub struct NewRole<'a> {
    pub role_id: u64,
    pub guild_id: u64,
    pub message_id: u64,
    pub emoji: &'a Emoji,
    pub created_by: u64,
    pub created_at: i64,
}

#[cfg(test)]
pub fn insert_role(conn: &Connection, role: &NewRole<'_>) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO reaction_roles (role_id, guild_id, message_id, emoji, emoji_key, created_by, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id(role.role_id),
            id(role.guild_id),
            id(role.message_id),
            role.emoji.display(),
            role.emoji.key(),
            id(role.created_by),
            role.created_at
        ],
    )?;
    Ok(())
}

/// The role a reaction on `message_id` with emoji `key` gives, if any.
pub fn role_for_reaction(conn: &Connection, message_id: u64, key: &str) -> rusqlite::Result<Option<u64>> {
    conn.query_row(
        "SELECT role_id FROM reaction_roles WHERE message_id = ?1 AND emoji_key = ?2",
        params![id(message_id), key],
        |r| r.get::<_, i64>(0).map(uid),
    )
    .optional()
}

pub fn is_roles_message(conn: &Connection, message_id: u64) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM roles_messages WHERE message_id = ?1)",
        [id(message_id)],
        |r| r.get(0),
    )
}

pub fn role(conn: &Connection, role_id: u64) -> rusqlite::Result<Option<ReactionRole>> {
    conn.query_row(
        "SELECT role_id, guild_id, message_id, emoji FROM reaction_roles WHERE role_id = ?1",
        [id(role_id)],
        |r| {
            Ok(ReactionRole {
                role_id: uid(r.get(0)?),
                guild_id: uid(r.get(1)?),
                message_id: uid(r.get(2)?),
                emoji: r.get(3)?,
            })
        },
    )
    .optional()
}

/// All of a guild's roles, oldest first (for posting them again in a new channel).
pub fn guild_roles(conn: &Connection, guild_id: u64) -> rusqlite::Result<Vec<ReactionRole>> {
    let mut stmt = conn.prepare(
        "SELECT role_id, guild_id, message_id, emoji FROM reaction_roles WHERE guild_id = ?1 AND role_id > 0
         ORDER BY created_at, rowid",
    )?;
    stmt.query_map([id(guild_id)], |r| {
        Ok(ReactionRole {
            role_id: uid(r.get(0)?),
            guild_id: uid(r.get(1)?),
            message_id: uid(r.get(2)?),
            emoji: r.get(3)?,
        })
    })?
    .collect()
}

pub fn move_role(conn: &Connection, role_id: u64, message_id: u64) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE reaction_roles SET message_id = ?2 WHERE role_id = ?1",
        params![id(role_id), id(message_id)],
    )?;
    Ok(())
}

pub fn delete_role(conn: &Connection, role_id: u64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM reaction_roles WHERE role_id = ?1", [id(role_id)])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unicode_and_custom_emoji() {
        assert_eq!(Emoji::parse(" 🎮 "), Ok(Emoji::Unicode("🎮".into())));
        assert_eq!(Emoji::parse("👍🏽"), Ok(Emoji::Unicode("👍🏽".into())));
        assert_eq!(
            Emoji::parse("<:pog:123>"),
            Ok(Emoji::Custom {
                name: "pog".into(),
                id: 123,
                animated: false
            })
        );
        assert_eq!(
            Emoji::parse("<a:dance:456>"),
            Ok(Emoji::Custom {
                name: "dance".into(),
                id: 456,
                animated: true
            })
        );
    }

    #[test]
    fn refuses_what_is_clearly_not_an_emoji() {
        for bad in [
            "",
            "  ",
            "abc",
            "1",
            "🎮 🎮",
            "<:pog:>",
            "<:pog:abc>",
            "<pog:1>",
            "<::1>",
            "<:pog:0>",
        ] {
            assert!(Emoji::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn keys_ignore_the_emoji_style_selector_and_custom_names() {
        assert_eq!(Emoji::parse("❤️").unwrap().key(), Emoji::parse("❤").unwrap().key());
        let a = Emoji::parse("<:old:99>").unwrap();
        let b = Emoji::parse("<:renamed:99>").unwrap();
        assert_eq!(a.key(), b.key());
        assert_ne!(Emoji::parse("🎮").unwrap().key(), Emoji::parse("🎲").unwrap().key());
    }

    #[test]
    fn displays_custom_emoji_as_discord_writes_them() {
        assert_eq!(Emoji::parse("<a:dance:456>").unwrap().display(), "<a:dance:456>");
        assert_eq!(Emoji::parse("<:pog:1>").unwrap().display(), "<:pog:1>");
    }

    #[test]
    fn colours_by_name_or_hex() {
        assert_eq!(parse_colour("Green"), Ok(0x2ECC71));
        assert_eq!(parse_colour("gray"), parse_colour("grey"));
        assert_eq!(parse_colour("#ff8800"), Ok(0xFF8800));
        assert_eq!(parse_colour("FF8800"), Ok(0xFF8800));
        assert_eq!(parse_colour("#000000"), Ok(0x010101), "pure black would mean no colour");
        for bad in ["", "rainbow", "#ff88", "#gg0000", "#ff88001"] {
            assert!(parse_colour(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn there_are_at_most_25_colours_for_autocomplete() {
        assert!(COLOURS.len() <= 25);
        assert_eq!(colour_suggestions("p"), vec!["purple", "pink"]);
        assert_eq!(colour_suggestions("").len(), COLOURS.len());
    }

    #[test]
    fn names_are_trimmed_and_checked() {
        assert_eq!(check_name("  Night   owls ", ["Admin"]), Ok("Night owls".into()));
        assert!(check_name("", ["Admin"]).is_err());
        assert!(check_name(&"x".repeat(101), ["Admin"]).is_err());
        assert!(check_name(&"x".repeat(100), ["Admin"]).is_ok());
        assert!(check_name("@everyone", ["Admin"]).is_err());
        assert!(check_name("Here", ["Admin"]).is_err());
    }

    #[test]
    fn an_existing_role_name_is_refused_in_any_case() {
        // The rule that keeps /addrole from handing out an existing role, like a moderator one.
        assert!(check_name("moderator", ["Moderator", "Admin"]).is_err());
        assert!(check_name("MODERATOR", ["Moderator"]).is_err());
    }

    #[test]
    fn three_roles_an_hour() {
        assert!(!rate_limited(0));
        assert!(!rate_limited(2));
        assert!(rate_limited(3));
    }

    #[test]
    fn the_first_message_has_the_heading_and_roles_never_use_at_everyone() {
        let empty = render(0, &[]);
        assert!(empty.starts_with("## React to get a role"));
        assert!(empty.ends_with("No roles yet."));
        let listed = render(
            0,
            &[Listed {
                emoji: "🎮".into(),
                role_id: 5,
            }],
        );
        assert!(listed.ends_with("\n🎮 <@&5>"));
        assert!(!listed.contains("No roles yet"));
        let later = render(
            1,
            &[Listed {
                emoji: "🎲".into(),
                role_id: 6,
            }],
        );
        assert_eq!(later, "\n🎲 <@&6>");
    }

    #[test]
    fn a_full_message_of_20_fits_discords_2000_characters() {
        let roles: Vec<Listed> = (0..ROLES_PER_MESSAGE)
            .map(|_| Listed {
                emoji: "<a:a_long_custom_emoji_name_xx:1234567890123456789>".into(),
                role_id: u64::MAX,
            })
            .collect();
        assert!(render(0, &roles).chars().count() <= 2000);
    }

    #[test]
    fn new_roles_go_in_the_first_message_with_room() {
        assert_eq!(message_with_room(&[]), None);
        assert_eq!(message_with_room(&[(1, 3)]), Some(1));
        assert_eq!(message_with_room(&[(1, 20), (2, 19)]), Some(2));
        assert_eq!(message_with_room(&[(1, 20), (2, 20)]), None);
        assert_eq!(message_with_room(&[(1, 20), (2, 5), (3, 0)]), Some(2));
    }

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION).unwrap();
        conn
    }

    fn add(conn: &Connection, role_id: u64, message_id: u64, emoji: &str, by: u64, at: i64) {
        let emoji = Emoji::parse(emoji).unwrap();
        insert_role(
            conn,
            &NewRole {
                role_id,
                guild_id: 1,
                message_id,
                emoji: &emoji,
                created_by: by,
                created_at: at,
            },
        )
        .unwrap();
    }

    #[test]
    fn storage_round_trip() {
        let mut conn = db();
        set_channel(&mut conn, 1, 10).unwrap();
        assert_eq!(channel(&conn, 1).unwrap(), Some(10));
        assert!(is_roles_channel(&conn, 10).unwrap());
        assert_eq!(add_message(&conn, 1, 10, 100).unwrap(), 0);
        assert_eq!(add_message(&conn, 1, 10, 101).unwrap(), 1);
        add(&conn, 7, 100, "🎮", 50, 1000);
        add(&conn, 8, 100, "<:pog:9>", 50, 1001);
        assert_eq!(messages(&conn, 1).unwrap(), vec![(100, 2), (101, 0)]);
        assert_eq!(role_for_reaction(&conn, 100, "u:🎮").unwrap(), Some(7));
        assert_eq!(role_for_reaction(&conn, 100, "c:9").unwrap(), Some(8));
        assert_eq!(role_for_reaction(&conn, 101, "u:🎮").unwrap(), None);
        let (position, listed) = message_roles(&conn, 100).unwrap().unwrap();
        assert_eq!(position, 0);
        assert_eq!(listed.iter().map(|l| l.role_id).collect::<Vec<_>>(), vec![7, 8]);
        assert!(emoji_taken(&conn, 1, "u:🎮").unwrap());
        assert!(
            !emoji_taken(&conn, 2, "u:🎮").unwrap(),
            "another server may use the same emoji"
        );
        delete_role(&conn, 7).unwrap();
        assert_eq!(role(&conn, 7).unwrap(), None);
        assert_eq!(messages(&conn, 1).unwrap(), vec![(100, 1), (101, 0)]);
    }

    #[test]
    fn one_emoji_per_server() {
        let conn = db();
        add(&conn, 7, 100, "❤️", 50, 1000);
        let again = Emoji::parse("❤").unwrap();
        let result = insert_role(
            &conn,
            &NewRole {
                role_id: 8,
                guild_id: 1,
                message_id: 100,
                emoji: &again,
                created_by: 50,
                created_at: 1001,
            },
        );
        assert!(
            result.is_err(),
            "the table itself refuses a second role on the same emoji"
        );
    }

    #[test]
    fn counts_only_this_persons_recent_roles() {
        let conn = db();
        add(&conn, 1, 100, "🎮", 50, 1000);
        add(&conn, 2, 100, "🎲", 50, 5000);
        add(&conn, 3, 100, "🎯", 51, 5000);
        assert_eq!(created_since(&conn, 1, 50, 5000 - 3600).unwrap(), 1);
        assert_eq!(created_since(&conn, 1, 50, 0).unwrap(), 2);
        assert_eq!(created_since(&conn, 1, 52, 0).unwrap(), 0);
    }

    #[test]
    fn a_new_channel_forgets_old_messages_but_keeps_roles() {
        let mut conn = db();
        set_channel(&mut conn, 1, 10).unwrap();
        add_message(&conn, 1, 10, 100).unwrap();
        add(&conn, 7, 100, "🎮", 50, 1000);
        forget_channel(&mut conn, 10).unwrap();
        assert_eq!(channel(&conn, 1).unwrap(), None);
        assert!(!is_roles_message(&conn, 100).unwrap());
        assert_eq!(guild_roles(&conn, 1).unwrap().len(), 1);
        set_channel(&mut conn, 1, 11).unwrap();
        assert_eq!(add_message(&conn, 1, 11, 200).unwrap(), 0, "positions start again at 0");
        move_role(&conn, 7, 200).unwrap();
        assert_eq!(role_for_reaction(&conn, 200, "u:🎮").unwrap(), Some(7));
    }

    #[test]
    fn a_reservation_counts_at_once_so_a_burst_cant_pass_the_limit() {
        let mut conn = db();
        add(&conn, 1, 100, "🎮", 50, 1000);
        add(&conn, 2, 100, "🎲", 50, 1001);
        let (a, b) = (Emoji::parse("🎯").unwrap(), Emoji::parse("🎳").unwrap());
        // The third is allowed and held; a fourth sent "at the same moment" sees it and is refused.
        assert!(matches!(
            reserve(&mut conn, 1, 50, &a, 1002).unwrap(),
            Reserved::Held(_)
        ));
        assert_eq!(reserve(&mut conn, 1, 50, &b, 1002).unwrap(), Reserved::RateLimited);
    }

    #[test]
    fn a_reserved_emoji_is_taken_for_everyone_else() {
        let mut conn = db();
        let e = Emoji::parse("🎮").unwrap();
        assert!(matches!(
            reserve(&mut conn, 1, 50, &e, 1000).unwrap(),
            Reserved::Held(_)
        ));
        assert_eq!(reserve(&mut conn, 1, 51, &e, 1000).unwrap(), Reserved::EmojiTaken);
    }

    #[test]
    fn confirm_makes_it_real_and_cancel_frees_the_slot() {
        let mut conn = db();
        set_channel(&mut conn, 1, 10).unwrap();
        add_message(&conn, 1, 10, 100).unwrap();
        let e = Emoji::parse("🎮").unwrap();
        let Reserved::Held(p) = reserve(&mut conn, 1, 50, &e, 1000).unwrap() else {
            panic!()
        };
        assert_eq!(
            role_for_reaction(&conn, 100, "u:🎮").unwrap(),
            None,
            "not live until confirmed"
        );
        assert!(
            guild_roles(&conn, 1).unwrap().is_empty(),
            "reservations are never re-posted"
        );
        assert!(confirm(&conn, p, 7, 100).unwrap());
        assert_eq!(role_for_reaction(&conn, 100, "u:🎮").unwrap(), Some(7));

        let other = Emoji::parse("🎲").unwrap();
        let Reserved::Held(q) = reserve(&mut conn, 1, 50, &other, 1001).unwrap() else {
            panic!()
        };
        cancel(&conn, q).unwrap();
        assert!(matches!(
            reserve(&mut conn, 1, 51, &other, 1002).unwrap(),
            Reserved::Held(_)
        ));
    }

    #[test]
    fn placeholders_are_unique_and_stale_ones_are_cleared() {
        let mut conn = db();
        let (a, b) = (Emoji::parse("🎮").unwrap(), Emoji::parse("🎲").unwrap());
        let Reserved::Held(p) = reserve(&mut conn, 1, 50, &a, 1000).unwrap() else {
            panic!()
        };
        let Reserved::Held(q) = reserve(&mut conn, 1, 51, &b, 1000).unwrap() else {
            panic!()
        };
        assert!(p < 0 && q < 0 && p != q);
        // A run that stopped halfway leaves a reservation: after STALE_RESERVATION_SECS it no longer blocks the emoji.
        let later = 1000 + STALE_RESERVATION_SECS;
        assert!(matches!(
            reserve(&mut conn, 1, 52, &a, later).unwrap(),
            Reserved::Held(_)
        ));
    }

    #[test]
    fn lists_every_roles_channel() {
        let mut conn = db();
        set_channel(&mut conn, 1, 10).unwrap();
        set_channel(&mut conn, 2, 20).unwrap();
        let mut all = all_channels(&conn).unwrap();
        all.sort();
        assert_eq!(all, vec![10, 20]);
    }
}
