//! Registers the slash commands globally without dropping Discord's **Entry Point command** (#32).
//!
//! Registration replaces the whole global command list (a bulk overwrite). When Activities are enabled for the
//! application (`/yagoodle`, #12), Discord adds an Entry Point command (type 4, `PRIMARY_ENTRY_POINT`) that this bot
//! doesn't define. Left out of the overwrite, it would either be deleted or make Discord refuse the whole
//! registration, which would stop the bot's setup (and every deploy would roll back on `/health`). So the list sent is
//! the bot's own commands **plus** any Entry Point command already there, unchanged.

use poise::serenity_prelude as serenity;
use serde_json::Value;

use crate::{Data, Error};

/// `PRIMARY_ENTRY_POINT`.
const ENTRY_POINT_TYPE: u64 = 4;

/// The fields of an existing Entry Point command that are sent back. Read-only ones (`application_id`, `version`,
/// `guild_id`) are left out; `id` makes Discord update it in place rather than make a new one.
const KEPT_FIELDS: &[&str] = &[
    "id",
    "type",
    "name",
    "name_localizations",
    "description",
    "description_localizations",
    "handler",
    "integration_types",
    "contexts",
    "nsfw",
    "default_member_permissions",
];

/// The Entry Point commands among `existing` (Discord's global commands), trimmed to what can be sent back.
pub fn entry_points(existing: &[Value]) -> Vec<Value> {
    existing
        .iter()
        .filter(|c| c.get("type").and_then(Value::as_u64) == Some(ENTRY_POINT_TYPE))
        .map(|c| {
            let kept = KEPT_FIELDS
                .iter()
                .filter_map(|&k| c.get(k).filter(|v| !v.is_null()).map(|v| (k.to_owned(), v.clone())))
                .collect();
            Value::Object(kept)
        })
        .collect()
}

/// The list to send: the bot's commands, then any Entry Point command Discord already has.
pub fn command_list(ours: Vec<Value>, existing: &[Value]) -> Vec<Value> {
    let mut list = ours;
    list.extend(entry_points(existing));
    list
}

/// Replaces the global commands with the bot's, keeping the Entry Point command.
pub async fn register_globally(http: &serenity::Http, commands: &[poise::Command<Data, Error>]) -> Result<(), Error> {
    let existing = http
        .get_global_commands()
        .await?
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()?;
    let ours = poise::builtins::create_application_commands(commands)
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<Vec<_>, _>>()?;
    let kept = entry_points(&existing).len();
    let list = command_list(ours, &existing);
    http.create_global_commands(&list).await?;
    println!(
        "Registered {} global commands{}.",
        list.len() - kept,
        if kept > 0 {
            " (and kept the Activity's Entry Point command)"
        } else {
            ""
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry_point() -> Value {
        json!({
            "id": "123", "type": 4, "application_id": "9", "version": "77", "guild_id": null,
            "name": "launch", "description": "", "handler": 2,
            "integration_types": [0, 1], "contexts": [0, 1, 2], "nsfw": false,
            "default_member_permissions": null
        })
    }

    #[test]
    fn keeps_an_existing_entry_point_command() {
        let ours = vec![json!({"type": 1, "name": "roll", "description": "Roll"})];
        let existing = vec![json!({"id": "5", "type": 1, "name": "roll"}), entry_point()];
        let list = command_list(ours.clone(), &existing);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], ours[0], "ours are sent as they are");
        let kept = &list[1];
        assert_eq!(
            kept["id"], "123",
            "the id makes Discord keep it rather than make a new one"
        );
        assert_eq!(kept["type"], 4);
        assert_eq!(kept["handler"], 2);
        assert_eq!(kept["name"], "launch");
    }

    #[test]
    fn drops_read_only_and_null_fields() {
        let kept = &entry_points(&[entry_point()])[0];
        for field in ["application_id", "version", "guild_id", "default_member_permissions"] {
            assert!(kept.get(field).is_none(), "{field}");
        }
        assert_eq!(kept["contexts"], json!([0, 1, 2]));
    }

    #[test]
    fn without_activities_the_list_is_just_ours() {
        let ours = vec![json!({"type": 1, "name": "ping"})];
        let existing = vec![
            json!({"id": "1", "type": 1, "name": "ping"}),
            json!({"id": "2", "type": 3, "name": "Purge"}),
        ];
        assert_eq!(command_list(ours.clone(), &existing), ours);
    }

    #[test]
    fn serenitys_command_serialises_the_fields_we_keep() {
        // The live path turns serenity's Command back into JSON: make sure type 4 and the handler survive that.
        let command: serenity::Command = serde_json::from_value(entry_point()).expect("serenity reads it");
        let back = serde_json::to_value(&command).unwrap();
        let kept = &entry_points(&[back])[0];
        assert_eq!(kept["type"], 4);
        assert_eq!(kept["handler"], 2);
        assert_eq!(kept["id"], "123");
    }
}
