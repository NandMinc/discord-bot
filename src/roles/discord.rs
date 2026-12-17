//! The Discord side of roles: what `/roles-setup`, `/addrole` and `/removerole` do, and the events (reactions,
//! messages posted in `#roles`, a role or the channel deleted). The decisions are in `super` and tested there; this
//! file only carries them out.
//!
//! The bot needs Manage Roles, Manage Channels, Manage Messages, Add Reactions and Read Message History, and can only
//! give roles below its own (the roles it creates start at the bottom, so that holds unless someone moves them).

use std::collections::HashSet;
use std::sync::Mutex;

use poise::serenity_prelude as serenity;
use serenity::{
    ChannelId, ChannelType, CreateAllowedMentions, CreateChannel, CreateMessage, EditMessage, EditRole, GuildId,
    MessageId, PermissionOverwrite, PermissionOverwriteType, Permissions, ReactionType, RoleId, UserId,
};

use super::Emoji;
use crate::db::Db;
use crate::{Data, Error};

/// The reply when something went wrong on Discord's side, usually a missing permission.
fn discord_failed(what: &str, e: &serenity::Error) -> String {
    eprintln!("roles: {what} failed: {e}");
    format!(
        "Couldn't {what}: Discord said \"{e}\". The bot needs the Manage Roles, Manage Channels, Manage Messages and Add \
         Reactions permissions."
    )
}

/// What a reaction is matched on: the same as [`Emoji::key`].
pub fn reaction_key(reaction: &ReactionType) -> Option<String> {
    match reaction {
        ReactionType::Custom { id, .. } => Some(format!("c:{id}")),
        ReactionType::Unicode(text) => Some(format!("u:{}", text.replace('\u{FE0F}', ""))),
        _ => None,
    }
}

fn reaction_type(emoji: &Emoji) -> ReactionType {
    match emoji {
        Emoji::Unicode(text) => ReactionType::Unicode(text.clone()),
        Emoji::Custom { name, id, animated } => ReactionType::Custom {
            animated: *animated,
            id: serenity::EmojiId::new(*id),
            name: Some(name.clone()),
        },
    }
}

/// The reaction for an emoji as stored (its display form).
fn stored_reaction(display: &str) -> Option<ReactionType> {
    Emoji::parse(display).ok().map(|e| reaction_type(&e))
}

/// The roles channels, kept in memory so ordinary messages cost no database query (#24). Loaded from the database
/// on first use and kept in step by `/roles-setup` and channel deletions.
static CHANNELS: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

async fn is_roles_channel(db: &Db, channel: u64) -> Result<bool, Error> {
    if let Some(set) = CHANNELS.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        return Ok(set.contains(&channel));
    }
    let all: HashSet<u64> = db.call(|c| super::all_channels(c)).await?.into_iter().collect();
    let found = all.contains(&channel);
    *CHANNELS.lock().unwrap_or_else(|p| p.into_inner()) = Some(all);
    Ok(found)
}

/// Records a change to the roles channels in the in-memory list (if it's loaded; otherwise the next load reads it).
fn note_channel(added: Option<u64>, removed: Option<u64>) {
    if let Some(set) = CHANNELS.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
        if let Some(id) = removed {
            set.remove(&id);
        }
        if let Some(id) = added {
            set.insert(id);
        }
    }
}

fn quiet() -> CreateAllowedMentions {
    CreateAllowedMentions::new()
}

/// Rewrites a roles message from what's stored.
async fn refresh(http: &serenity::Http, db: &Db, channel_id: ChannelId, message_id: u64) -> Result<(), Error> {
    let Some((position, roles)) = db.call(move |c| super::message_roles(c, message_id)).await? else {
        return Ok(());
    };
    let edit = EditMessage::new()
        .content(super::render(position, &roles))
        .allowed_mentions(quiet());
    channel_id.edit_message(http, MessageId::new(message_id), edit).await?;
    Ok(())
}

/// Posts a new roles message in the channel and records it. Returns its ID.
async fn post_message(http: &serenity::Http, db: &Db, guild: u64, channel_id: ChannelId) -> Result<u64, Error> {
    let position = db.call(move |c| super::messages(c, guild).map(|m| m.len())).await?;
    let message = CreateMessage::new()
        .content(super::render(position, &[]))
        .allowed_mentions(quiet());
    let sent = channel_id.send_message(http, message).await?;
    let (message_id, channel) = (sent.id.get(), channel_id.get());
    db.call(move |c| super::add_message(c, guild, channel, message_id))
        .await?;
    Ok(message_id)
}

/// The category to put `#roles` in: the one the command was used in (from a thread, its channel's).
async fn category_of(http: &serenity::Http, channel_id: ChannelId) -> Option<ChannelId> {
    let channel = http.get_channel(channel_id).await.ok()?.guild()?;
    let is_thread = matches!(
        channel.kind,
        ChannelType::PublicThread | ChannelType::PrivateThread | ChannelType::NewsThread
    );
    if !is_thread {
        return channel.parent_id;
    }
    let parent = http.get_channel(channel.parent_id?).await.ok()?.guild()?;
    parent.parent_id
}

/// `/roles-setup`. Returns the reply.
pub async fn setup(ctx: &serenity::Context, data: &Data, guild_id: GuildId, used_in: ChannelId) -> String {
    match try_setup(ctx, data, guild_id, used_in).await {
        Ok(reply) => reply,
        Err(e) => {
            eprintln!("roles: /roles-setup failed: {e}");
            format!("Couldn't set up the roles channel: {e}")
        }
    }
}

async fn try_setup(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    used_in: ChannelId,
) -> Result<String, Error> {
    let http = &ctx.http;
    let guild = guild_id.get();
    let channels = guild_id.channels(http).await?;
    let known = data.db.call(move |c| super::channel(c, guild)).await?;
    if let Some(known) = known
        && channels.contains_key(&ChannelId::new(known))
    {
        return Ok(format!("The roles channel is already set up: <#{known}>."));
    }
    if let Some(existing) = channels
        .values()
        .find(|c| c.name == super::CHANNEL_NAME && c.kind == ChannelType::Text)
    {
        return Ok(format!(
            "There's already a channel called #{} (<#{}>). Rename or delete it first, then run this again.",
            super::CHANNEL_NAME,
            existing.id
        ));
    }

    // Members can read and click the existing reactions, but not post or add new reactions: the channel stays
    // just the list. The bot may do all of that (it needs to, to keep the list).
    let everyone = PermissionOverwrite {
        allow: Permissions::empty(),
        deny: Permissions::SEND_MESSAGES
            | Permissions::SEND_MESSAGES_IN_THREADS
            | Permissions::CREATE_PUBLIC_THREADS
            | Permissions::CREATE_PRIVATE_THREADS
            | Permissions::ADD_REACTIONS,
        kind: PermissionOverwriteType::Role(RoleId::new(guild)),
    };
    let bot = PermissionOverwrite {
        allow: Permissions::VIEW_CHANNEL
            | Permissions::SEND_MESSAGES
            | Permissions::ADD_REACTIONS
            | Permissions::MANAGE_MESSAGES
            | Permissions::READ_MESSAGE_HISTORY,
        deny: Permissions::empty(),
        kind: PermissionOverwriteType::Member(ctx.cache.current_user().id),
    };
    let mut builder = CreateChannel::new(super::CHANNEL_NAME)
        .kind(ChannelType::Text)
        .topic("React to get a role. Add one with /addrole.")
        .permissions(vec![everyone, bot])
        .audit_log_reason("/roles-setup");
    if let Some(category) = category_of(http, used_in).await {
        builder = builder.category(category);
    }
    let channel = match guild_id.create_channel(http, builder).await {
        Ok(channel) => channel,
        Err(e) => return Ok(discord_failed("create the channel", &e)),
    };
    let channel_id = channel.id.get();
    data.db.call(move |c| super::set_channel(c, guild, channel_id)).await?;
    note_channel(Some(channel_id), known);

    // Post the heading, then any roles from an earlier roles channel that was deleted (if their role still exists).
    let first = post_message(http, &data.db, guild, channel.id).await?;
    let still_there = guild_id.roles(http).await?;
    let old = data.db.call(move |c| super::guild_roles(c, guild)).await?;
    let mut message = first;
    let mut on_message = 0;
    for role in old {
        if !still_there.contains_key(&RoleId::new(role.role_id)) {
            let gone = role.role_id;
            data.db.call(move |c| super::delete_role(c, gone)).await?;
            continue;
        }
        if on_message == super::ROLES_PER_MESSAGE {
            message = post_message(http, &data.db, guild, channel.id).await?;
            on_message = 0;
        }
        let (role_id, target) = (role.role_id, message);
        data.db.call(move |c| super::move_role(c, role_id, target)).await?;
        if let Some(reaction) = stored_reaction(&role.emoji) {
            let _ = channel
                .id
                .create_reaction(http, MessageId::new(message), reaction)
                .await;
        }
        on_message += 1;
    }
    for (message_id, _) in data.db.call(move |c| super::messages(c, guild)).await? {
        refresh(http, &data.db, channel.id, message_id).await?;
    }
    Ok(format!(
        "Done: <#{channel_id}>. Anyone can now add a role there with `/addrole`."
    ))
}

/// What `/addrole` was given.
pub struct AddRole {
    pub name: String,
    pub emoji: String,
    pub colour: Option<String>,
}

/// `/addrole`. Returns the reply.
pub async fn add(ctx: &serenity::Context, data: &Data, guild_id: GuildId, user: UserId, args: AddRole) -> String {
    match try_add(ctx, data, guild_id, user, args).await {
        Ok(reply) => reply,
        Err(e) => {
            eprintln!("roles: /addrole failed: {e}");
            format!("Couldn't add the role: {e}")
        }
    }
}

async fn try_add(
    ctx: &serenity::Context,
    data: &Data,
    guild_id: GuildId,
    user: UserId,
    args: AddRole,
) -> Result<String, Error> {
    let http = &ctx.http;
    let (guild, user_id) = (guild_id.get(), user.get());
    let Some(channel) = data.db.call(move |c| super::channel(c, guild)).await? else {
        return Ok("There's no roles channel yet: an admin can make one with `/roles-setup`.".into());
    };
    let channel_id = ChannelId::new(channel);

    let emoji = match Emoji::parse(&args.emoji) {
        Ok(emoji) => emoji,
        Err(why) => return Ok(format!("That emoji won't work: {why}.")),
    };
    let colour = match args.colour.as_deref().map(super::parse_colour).transpose() {
        Ok(colour) => colour,
        Err(why) => return Ok(format!("That colour won't work: {why}.")),
    };
    let existing = guild_id.roles(http).await?;
    let name = match super::check_name(&args.name, existing.values().map(|r| r.name.as_str())) {
        Ok(name) => name,
        Err(why) => return Ok(format!("That name won't work: {why}.")),
    };
    let now = chrono::Utc::now().timestamp();

    // Check the emoji and the hourly limit and hold the slot, in one step (see `super::reserve`).
    let wanted = emoji.clone();
    let held = data
        .db
        .call(move |c| super::reserve(c, guild, user_id, &wanted, now))
        .await?;
    let placeholder = match held {
        super::Reserved::Held(placeholder) => placeholder,
        super::Reserved::EmojiTaken => {
            return Ok(format!(
                "{} is already used for a role here: pick another emoji.",
                emoji.display()
            ));
        }
        super::Reserved::RateLimited => {
            return Ok(format!(
                "You've added {} roles in the last hour: try again later.",
                super::MAX_ADDS_PER_HOUR
            ));
        }
    };

    let result = create_reserved(http, data, guild_id, channel_id, placeholder, &name, colour, &emoji).await;
    if !matches!(result, Ok(Created::Done(_))) {
        // Anything short of a finished role gives the slot back.
        let _ = data.db.call(move |c| super::cancel(c, placeholder)).await;
    }
    match result {
        Ok(Created::Done(role_id)) => Ok(format!(
            "Added <@&{role_id}>: react with {} in <#{channel}> to get it.",
            emoji.display()
        )),
        Ok(Created::Refused(reply)) => Ok(reply),
        Err(e) => Err(e),
    }
}

enum Created {
    Done(u64),
    /// Discord said no (a permission, or an emoji it doesn't accept): the reply explains.
    Refused(String),
}

/// The Discord half of `/addrole`, once the slot is held: the role, its reaction, then the stored row.
#[allow(clippy::too_many_arguments)]
async fn create_reserved(
    http: &serenity::Http,
    data: &Data,
    guild_id: GuildId,
    channel_id: ChannelId,
    placeholder: i64,
    name: &str,
    colour: Option<u32>,
    emoji: &Emoji,
) -> Result<Created, Error> {
    let guild = guild_id.get();
    // Where it goes: the first message with room, or a new one.
    let messages = data.db.call(move |c| super::messages(c, guild)).await?;
    let message_id = match super::message_with_room(&messages) {
        Some(id) => id,
        None => post_message(http, &data.db, guild, channel_id).await?,
    };

    // The role itself: no permissions at all, mentionable. Created roles start at the bottom of the list.
    let mut builder = EditRole::new()
        .name(name)
        .permissions(Permissions::empty())
        .mentionable(true)
        .audit_log_reason("/addrole");
    if let Some(colour) = colour {
        builder = builder.colour(colour);
    }
    let role = match guild_id.create_role(http, builder).await {
        Ok(role) => role,
        Err(e) => return Ok(Created::Refused(discord_failed("create the role", &e))),
    };

    // Discord decides whether the emoji is real. If it refuses, undo the role.
    if let Err(e) = channel_id
        .create_reaction(http, MessageId::new(message_id), reaction_type(emoji))
        .await
    {
        let _ = guild_id.delete_role(http, role.id).await;
        eprintln!("roles: reaction {} refused: {e}", emoji.display());
        return Ok(Created::Refused(format!(
            "Discord didn't accept {} as a reaction, so no role was made. Use a standard emoji or one from this server.",
            emoji.display()
        )));
    }

    let role_id = role.id.get();
    let confirmed = data
        .db
        .call(move |c| super::confirm(c, placeholder, role_id, message_id))
        .await;
    if !matches!(confirmed, Ok(true)) {
        let _ = guild_id.delete_role(http, role.id).await;
        let _ = channel_id
            .delete_reaction_emoji(http, MessageId::new(message_id), reaction_type(emoji))
            .await;
        return match confirmed {
            Err(e) => Err(e.into()),
            Ok(_) => Ok(Created::Refused(
                "That took too long and was cancelled: try again.".into(),
            )),
        };
    }
    refresh(http, &data.db, channel_id, message_id).await?;
    Ok(Created::Done(role_id))
}

/// `/removerole`. Only roles `/addrole` made. Returns the reply.
pub async fn remove(ctx: &serenity::Context, data: &Data, guild_id: GuildId, role_id: RoleId) -> String {
    match try_remove(ctx, data, guild_id, role_id).await {
        Ok(reply) => reply,
        Err(e) => {
            eprintln!("roles: /removerole failed: {e}");
            format!("Couldn't remove the role: {e}")
        }
    }
}

async fn try_remove(ctx: &serenity::Context, data: &Data, guild_id: GuildId, role_id: RoleId) -> Result<String, Error> {
    let http = &ctx.http;
    let id = role_id.get();
    let Some(role) = data.db.call(move |c| super::role(c, id)).await? else {
        return Ok("That role wasn't made with `/addrole`, so this bot leaves it alone.".into());
    };
    if role.guild_id != guild_id.get() {
        return Ok("That role isn't from this server.".into());
    }
    if let Err(e) = guild_id.delete_role(http, role_id).await {
        return Ok(discord_failed("delete the role", &e));
    }
    // The GuildRoleDelete event then tidies the list (see `forget_role`); do it here too in case it's missed.
    forget_role(http, &data.db, id).await?;
    Ok(format!("Removed the {} role.", role.emoji))
}

/// Drops a role from the list: its row, its reaction, and the message text.
async fn forget_role(http: &serenity::Http, db: &Db, role_id: u64) -> Result<(), Error> {
    let Some(role) = db.call(move |c| super::role(c, role_id)).await? else {
        return Ok(());
    };
    db.call(move |c| super::delete_role(c, role_id)).await?;
    let guild = role.guild_id;
    if let Some(channel) = db.call(move |c| super::channel(c, guild)).await? {
        let channel_id = ChannelId::new(channel);
        if let Some(reaction) = stored_reaction(&role.emoji) {
            let _ = channel_id
                .delete_reaction_emoji(http, MessageId::new(role.message_id), reaction)
                .await;
        }
        refresh(http, db, channel_id, role.message_id).await?;
    }
    Ok(())
}

/// Handles the events roles care about. Errors are logged, never fatal.
pub async fn on_event(framework: poise::FrameworkContext<'_, Data, Error>, event: &serenity::FullEvent) {
    let ctx = framework.serenity_context;
    let data = framework.user_data;
    if let Err(e) = handle(ctx, data, framework.bot_id(), event).await {
        eprintln!("roles: event failed: {e}");
    }
}

async fn handle(ctx: &serenity::Context, data: &Data, bot: UserId, event: &serenity::FullEvent) -> Result<(), Error> {
    let http = &ctx.http;
    match event {
        serenity::FullEvent::ReactionAdd { add_reaction: r }
        | serenity::FullEvent::ReactionRemove { removed_reaction: r } => {
            let adding = matches!(event, serenity::FullEvent::ReactionAdd { .. });
            let (Some(user), Some(guild_id)) = (r.user_id, r.guild_id) else {
                return Ok(());
            };
            if user == bot || r.member.as_ref().is_some_and(|m| m.user.bot) {
                return Ok(());
            }
            let Some(key) = reaction_key(&r.emoji) else {
                return Ok(());
            };
            let message_id = r.message_id.get();
            let (role, ours) = data
                .db
                .call(move |c| {
                    Ok((
                        super::role_for_reaction(c, message_id, &key)?,
                        super::is_roles_message(c, message_id)?,
                    ))
                })
                .await?;
            match (role, adding) {
                (Some(role), true) => {
                    http.add_member_role(guild_id, user, RoleId::new(role), Some("reaction role"))
                        .await?
                }
                (Some(role), false) => {
                    http.remove_member_role(guild_id, user, RoleId::new(role), Some("reaction role"))
                        .await?
                }
                // A reaction that isn't a role's (only admins can add new ones there): take it off to keep the list clear.
                (None, true) if ours => {
                    let _ = r
                        .channel_id
                        .delete_reaction(http, r.message_id, Some(user), r.emoji.clone())
                        .await;
                }
                _ => {}
            }
        }
        // #roles holds only the bot's list: anything else posted there (admins can) is removed.
        serenity::FullEvent::Message { new_message } => {
            if new_message.author.id == bot || new_message.guild_id.is_none() {
                return Ok(());
            }
            let channel = new_message.channel_id.get();
            if is_roles_channel(&data.db, channel).await? {
                let _ = new_message.delete(http).await;
            }
        }
        serenity::FullEvent::GuildRoleDelete { removed_role_id, .. } => {
            forget_role(http, &data.db, removed_role_id.get()).await?;
        }
        serenity::FullEvent::ChannelDelete { channel, .. } => {
            let id = channel.id.get();
            data.db.call(move |c| super::forget_channel(c, id)).await?;
            note_channel(None, Some(id));
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reaction_keys_match_emoji_keys() {
        // A reaction from Discord must find the role stored from what was typed in /addrole.
        for typed in ["🎮", "❤️", "❤", "👍🏽"] {
            let stored = Emoji::parse(typed).unwrap();
            assert_eq!(reaction_key(&reaction_type(&stored)), Some(stored.key()), "{typed}");
        }
        let custom = Emoji::parse("<:pog:42>").unwrap();
        let from_discord = ReactionType::Custom {
            animated: false,
            id: serenity::EmojiId::new(42),
            name: Some("renamed".into()),
        };
        assert_eq!(reaction_key(&from_discord), Some(custom.key()));
        // Discord sends ❤ with the selector even if it was stored without, and the other way round.
        assert_eq!(
            reaction_key(&ReactionType::Unicode("❤\u{FE0F}".into())),
            Some(Emoji::parse("❤").unwrap().key())
        );
    }

    #[test]
    fn stored_emoji_turn_back_into_reactions() {
        assert_eq!(stored_reaction("🎮"), Some(ReactionType::Unicode("🎮".into())));
        assert!(matches!(
            stored_reaction("<a:dance:7>"),
            Some(ReactionType::Custom { animated: true, .. })
        ));
    }
}
