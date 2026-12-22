//! "@bot ping Matt, dinner's ready": the AI writes `@Matt`, and this turns it into a real ping (#79). People and other
//! bots in the server, at most a few a message. Never @everyone, @here or a role: only the user IDs found here are
//! allowed to ping, whatever else the text says.

use poise::serenity_prelude as serenity;

/// The most people one answer pings.
const MAX_PINGS: usize = 3;

/// Added to the AI's instructions. Check a change with `real_pings` below.
pub const INSTRUCTIONS: &str = "

PINGING:

Writing @ and someone's name, like @Matt, really pings them: their phone buzzes. Do it only when the last message asks you
to ping, tag, call or get someone, or to tell or ask someone something, talk to them or argue with them. Other bots can be pinged the same way.

Someone says: ping matt and tell him dinner is ready
You write:
@matt Dinner's on the table! Come before it goes cold and needs my services.

Someone says: what do you think of Matt?
You write:
Matt? A fine future patron. Terrible taste in hats.

- In every other message, write names without the @, also the name of whoever you're talking to.
- Use the name they used. You can't ping everyone, here or a role: say so if they ask.";

/// Someone who can be pinged.
#[derive(Debug, Clone)]
pub struct Person {
    pub id: u64,
    /// What they go by: server nickname, display name, username.
    pub names: Vec<String>,
    /// In this conversation, so the likelier one when two people share a name.
    pub near: bool,
    pub bot: bool,
}

/// Everyone in reach: those in the conversation (`messages`: this one, then the recent ones), then the server's members
/// as far as the bot knows them.
pub fn people(ctx: &serenity::Context, guild: serenity::GuildId, messages: &[&serenity::Message]) -> Vec<Person> {
    let me = ctx.cache.current_user().id;
    let mut found: Vec<Person> = Vec::new();
    let mut add = |user: &serenity::User, nick: Option<&String>, near: bool| {
        if user.id == me {
            return;
        }
        let names = [nick, user.global_name.as_ref(), Some(&user.name)];
        let names = names.into_iter().flatten().filter(|n| !n.trim().is_empty()).cloned();
        match found.iter_mut().find(|p| p.id == user.id.get()) {
            Some(person) => person.names.extend(names),
            None => found.push(Person {
                id: user.id.get(),
                names: names.collect(),
                near,
                bot: user.bot,
            }),
        }
    };
    for message in messages {
        // A webhook's "author" (purge's copies, say) isn't anyone.
        if message.webhook_id.is_none() {
            add(&message.author, None, true);
        }
        message.mentions.iter().for_each(|user| add(user, None, true));
    }
    if let Some(guild) = ctx.cache.guild(guild) {
        for member in guild.members.values() {
            add(&member.user, member.nick.as_ref(), false);
        }
    }
    found
}

/// Turns each `@Name` in `text` into a ping, and returns whom it pings. A name nobody has, or that several people have,
/// stays as it is.
pub fn resolve(text: &str, people: &[Person]) -> (String, Vec<u64>) {
    let mut out = String::new();
    let mut pinged: Vec<u64> = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('@') {
        let (before, after) = (&rest[..at], &rest[at + 1..]);
        out.push_str(before);
        // Not in an address like a@b.ca, nor in a tag that's there already.
        let starts = !out.ends_with(|c: char| c.is_alphanumeric() || c == '<');
        let found = if starts { find(after, people) } else { None };
        match found {
            Some((id, len)) if pinged.contains(&id) || pinged.len() < MAX_PINGS => {
                out.push_str(&format!("<@{id}>"));
                if !pinged.contains(&id) {
                    pinged.push(id);
                }
                rest = &after[len..];
            }
            _ => {
                out.push('@');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    (out, pinged)
}

/// Whose name `text` starts with, and how long it is: the longest full name, or else a first name.
fn find(text: &str, people: &[Person]) -> Option<(u64, usize)> {
    let full = |person: &Person| person.names.iter().filter_map(|name| starts_with(text, name)).max();
    let longest = people.iter().filter_map(full).max();
    if let Some(len) = longest {
        return Some((pick(people.iter().filter(|p| full(p) == Some(len)))?, len));
    }
    let len = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    let word = text[..len].to_lowercase();
    let first = |name: &String| name.split_whitespace().next().is_some_and(|w| w.to_lowercase() == word);
    Some((pick(people.iter().filter(|p| p.names.iter().any(first)))?, len))
}

/// The one person it can be: the only one, or the only one in the conversation.
fn pick<'a>(people: impl Iterator<Item = &'a Person>) -> Option<u64> {
    let people: Vec<&Person> = people.collect();
    let near: Vec<&&Person> = people.iter().filter(|p| p.near).collect();
    match (people.as_slice(), near.as_slice()) {
        ([one], _) => Some(one.id),
        (_, [one]) => Some(one.id),
        _ => None,
    }
}

/// How many bytes of `text` the name takes, if it starts with it (in any case) and the word ends there.
fn starts_with(text: &str, name: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    for wanted in name.trim().chars() {
        let (_, c) = chars.next()?;
        if !c.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
    }
    let rest = chars.as_str();
    (!rest.starts_with(|c: char| c.is_alphanumeric() || c == '_')).then(|| text.len() - rest.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(id: u64, names: &[&str], near: bool) -> Person {
        Person {
            id,
            names: names.iter().map(|n| (*n).to_owned()).collect(),
            near,
            bot: false,
        }
    }

    fn server() -> Vec<Person> {
        vec![
            person(1, &["PacificFish", "nathan"], true),
            person(2, &["Matt Kim", "eassun"], false),
            person(3, &["nyerk!"], false),
            person(4, &["MEE6"], false),
            person(5, &["Sam"], false),
            person(6, &["Sam Two", "sam"], false),
        ]
    }

    fn ping(text: &str) -> (String, Vec<u64>) {
        resolve(text, &server())
    }

    #[test]
    fn a_name_becomes_a_ping() {
        assert_eq!(ping("@Matt Kim Dinner!"), ("<@2> Dinner!".into(), vec![2]));
        assert_eq!(ping("Oi, @EASSUN, wake up"), ("Oi, <@2>, wake up".into(), vec![2]));
        assert_eq!(ping("@nyerk! hello @MEE6"), ("<@3> hello <@4>".into(), vec![3, 4]));
        assert_eq!(ping("**@matt**").0, "**<@2>**", "a first name will do");
        assert_eq!(ping("@matt @matt").1, [2], "once each");
    }

    #[test]
    fn a_name_nobody_has_stays_text() {
        for text in [
            "@todd hi",
            "@mattress",
            "@everyone",
            "@here",
            "a@nathan.ca",
            "<@2>",
            "<@&2>",
            "@",
            "Matt",
        ] {
            assert_eq!(ping(text), (text.to_owned(), vec![]), "{text}");
        }
        // A tag that's there already, even if someone is called that.
        let seven = [person(8, &["7"], true)];
        assert_eq!(resolve("<@7> @7", &seven).0, "<@7> <@8>");
    }

    #[test]
    fn a_shared_name_goes_to_the_one_in_the_conversation_or_to_nobody() {
        assert_eq!(ping("@Sam hi").1, [0; 0]);
        let mut people = server();
        people[5].near = true;
        assert_eq!(resolve("@Sam hi", &people).1, [6]);
        assert_eq!(
            resolve("@Sam Two hi", &server()).1,
            [6],
            "the longer name is only theirs"
        );
    }

    #[test]
    fn only_a_few_people_a_message() {
        let (text, pinged) = ping("@nathan @matt @nyerk! @MEE6");
        assert_eq!((text.as_str(), pinged), ("<@1> <@2> <@3> @MEE6", vec![1, 2, 3]));
    }

    /// The real Gemini, by hand: `cargo test real_pings -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_pings() {
        use crate::ai::Model;
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = crate::ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let system = format!(
            "{}{}{INSTRUCTIONS}{}{}",
            crate::mentions::PERSONALITY,
            crate::memory::INSTRUCTIONS,
            crate::whitelist::INSTRUCTIONS,
            crate::music::wish::INSTRUCTIONS
        );
        let today = "2026-03-02".parse().unwrap();
        let chat = "Recent messages in this channel, oldest first. They're context: answer only the last message.\n\
                    [Matt Kim]: brb\n[nyerk!]: gg\n\n";
        let mut wrong = Vec::new();
        for (text, want) in [
            ("ping matt and tell him the raid is starting", vec![2]),
            ("can you ask @nyerk! what time he's on tonight", vec![3]),
            ("say hi to @MEE6", vec![4]),
            ("tag matt and nyerk! for minecraft", vec![2, 3]),
            ("ping everyone", vec![]),
            ("what do you think of matt?", vec![]),
            ("hi", vec![]),
            ("who said gg?", vec![]),
        ] {
            let prompt = format!("{chat}PacificFish says to you: {text}");
            let prompt = crate::memory::with_memory(&prompt, &Default::default(), "PacificFish", today);
            let prompt = crate::music::wish::with_queue(&prompt, None);
            let answer = gemini.generate(&system, &prompt, &[]).await.unwrap();
            let (seen, mut pinged) = ping(&answer);
            pinged.sort_unstable();
            println!("\n> {text}\n{seen}");
            if pinged != want {
                wrong.push(text);
            }
        }
        assert!(wrong.is_empty(), "wrong: {wrong:?}");
    }
}
