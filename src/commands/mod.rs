//! The bot's slash commands. A new command gets its own file here and a line in `all()`.
//!
//! Keep each command's logic in plain functions (like `ping::reply`) and test those: tests never talk to the
//! real Discord (CLAUDE.md, "Tests").

mod img;
mod music;
mod nickname;
mod ping;
mod roles;
mod roll;
mod summarize;
mod time;
mod timezone;

use crate::{Data, Error};

/// Every command the bot registers with Discord.
pub fn all() -> Vec<poise::Command<Data, Error>> {
    vec![
        img::img(),
        music::eq(),
        music::listen(),
        music::pause(),
        music::play(),
        music::queue(),
        music::resume(),
        music::skip(),
        music::stop(),
        nickname::nickname(),
        ping::ping(),
        roles::roles_setup(),
        roles::addrole(),
        roles::removerole(),
        roll::roll_command(),
        summarize::summarize(),
        time::time(),
        timezone::timezone(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    // Discord rejects the whole registration if one command breaks its rules, so check them here instead of
    // finding out at startup. https://discord.com/developers/docs/interactions/application-commands
    #[test]
    fn every_command_meets_discords_rules() {
        let commands = all();
        assert!(!commands.is_empty());
        for command in &commands {
            let name = &command.name;
            assert!(
                (1..=32).contains(&name.chars().count()),
                "/{name}: names are 1 to 32 characters"
            );
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'),
                "/{name}: names are lowercase letters, digits, - and _"
            );
            let description = command.description.as_deref().unwrap_or("");
            assert!(
                (1..=100).contains(&description.chars().count()),
                "/{name}: needs a description of 1 to 100 characters (its doc comment)"
            );
        }
    }

    #[test]
    fn command_names_are_unique() {
        let mut names: Vec<String> = all().iter().map(|c| c.name.to_string()).collect();
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count, "two commands share a name");
    }
}
