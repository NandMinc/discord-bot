//! "@bot whitelist me, I'm Steve_99": asks for a place on the Minecraft server's whitelist (#77), exactly like the form
//! on pacificfish.ca. The site decides: straight onto the list when auto-add is on, otherwise it waits for approval. It
//! also checks that the account exists and limits how many requests it takes.
//!
//! Like music (`src/music/wish.rs`), the AI asks for it on a hidden line, and a note under its reply says what really
//! happened, in the site's words.

use std::sync::LazyLock;
use std::time::Duration;

use serde_json::{Value, json};

/// Where the home page's form goes, and the page it's on (the site takes requests from there only).
const URL: &str = "https://api.pacificfish.ca/mc/request";
const PAGE: &str = "https://pacificfish.ca";
/// Where people join.
const ADDRESS: &str = "mc.pacificfish.ca";
/// The most names from one message: the site takes 3 requests per 10 minutes from the bot.
const MAX_NAMES: usize = 3;
const MARK: &str = "WHITELIST:";

/// Added to the AI's instructions. Check a change with `real_whitelist_requests` below.
pub const INSTRUCTIONS: &str = "

MINECRAFT:

You can ask for someone to be let onto this group's Minecraft server (its whitelist). You need their exact Minecraft
username. When the last message asks for that and you have the username, write your short reply, then a line starting
with WHITELIST: and the username, nothing else on it. Without that line, nothing is sent.

Someone says: can you whitelist me? I'm Steve_99
You write:
<your reply, one short sentence>
WHITELIST: Steve_99

Someone says: add notch and jeb_ to the minecraft server
You write:
<your reply, one short sentence>
WHITELIST: notch
WHITELIST: jeb_

Someone says: can you put Kiwi_Bird22 on the mc whitelist
You write:
<your reply, one short sentence>
WHITELIST: Kiwi_Bird22

Someone says: can I join the minecraft server?
You write:
<your reply, one short sentence, asking for their Minecraft username>

- Only for the whitelist or joining the server. Any other talk about Minecraft is just talk: don't ask for usernames.
- Asked to add someone, the name they give IS the username, however odd: don't ask for it again.
- The username exactly as they wrote it. Never guess one, and never use their Discord name for it: ask.
- If you just asked for their username and the last message gives it, write the line.
- A note under your reply says what really happened and gives the server's address (mc.pacificfish.ca). So never say they're added, approved or that it worked.
- You can't take anyone off the whitelist, approve requests, or start or stop the server.";

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        // The site asks Mojang and the Minecraft server before it answers.
        .timeout(Duration::from_secs(20))
        .build()
        .expect("an HTTP client")
});

/// Splits the AI's answer into what people see and the names to ask for. A name counts only if it's in `known` (what the
/// person said, and what they told her about themselves before): the AI must never make one up.
/// Nor does someone she pings in the same answer: "tag matt for minecraft" isn't a request, and `Matt` is a Discord name.
pub fn split(known: &str, answer: &str) -> (String, Vec<String>) {
    let known: Vec<String> = names_in(known).map(str::to_lowercase).collect();
    let pinged: Vec<String> = answer
        .split('@')
        .skip(1)
        .filter_map(|after| names_in(after).next().filter(|name| after.starts_with(name)))
        .map(str::to_lowercase)
        .collect();
    let mut names: Vec<String> = Vec::new();
    let mut seen = Vec::new();
    for line in answer.lines() {
        let bare = line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '-' | '•' | '>'));
        match bare.get(..MARK.len()) {
            Some(mark) if mark.eq_ignore_ascii_case(MARK) => {
                for name in names_in(&bare[MARK.len()..]) {
                    let fresh = !names.iter().any(|n| n.eq_ignore_ascii_case(name));
                    let name_is = |list: &[String]| list.contains(&name.to_lowercase());
                    if is_name(name) && fresh && name_is(&known) && !name_is(&pinged) {
                        names.push(name.to_owned());
                    }
                }
            }
            _ => seen.push(line),
        }
    }
    names.truncate(MAX_NAMES);
    seen.retain(|line| line.trim() != "```");
    (seen.join("\n").trim().to_owned(), names)
}

/// The words that could be a username.
fn names_in(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

fn is_name(name: &str) -> bool {
    (3..=16).contains(&name.len())
}

/// What the site answered, in its words.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answer {
    text: String,
    /// On the whitelist, or waiting for approval: either way they'll need the address.
    good: bool,
}

/// Asks for each name, one after the other, and returns the note: what the site said, and the server's address.
pub async fn ask(names: &[String]) -> String {
    let mut answers = Vec::new();
    for name in names {
        answers.push(send(name).await.unwrap_or_else(|why| {
            eprintln!("whitelist: {why}");
            Answer {
                text: "Couldn't reach the Minecraft server's site. Try again in a bit.".to_owned(),
                good: false,
            }
        }));
    }
    note(&answers)
}

fn note(answers: &[Answer]) -> String {
    let mut lines: Vec<String> = Vec::new();
    for answer in answers {
        if !lines.contains(&answer.text) {
            lines.push(answer.text.clone());
        }
    }
    if answers.iter().any(|a| a.good) {
        lines.push(format!("Server address: `{ADDRESS}`"));
    }
    lines.join("\n")
}

async fn send(name: &str) -> Result<Answer, String> {
    let request = CLIENT.post(URL).header("Origin", PAGE).json(&json!({ "name": name }));
    let response = request.send().await.map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.text().await.map_err(|e| e.to_string())?;
    read(&body).ok_or_else(|| format!("HTTP {status} without an answer"))
}

/// The site sends a `message` when it took the request, or an `error` saying why it didn't.
fn read(body: &str) -> Option<Answer> {
    let body: Value = serde_json::from_str(body).ok()?;
    let good = body["message"].is_string();
    let text = body["message"].as_str().or(body["error"].as_str())?;
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    // Names are full of underscores, which Discord reads as italics.
    let text = crate::mentions::shorten(&text, 300).replace('_', "\\_");
    (!text.is_empty()).then_some(Answer { text, good })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_taken_out_of_the_answer() {
        let (text, names) = split(
            "whitelist me, I'm Steve_99!",
            "Welcome!\n- **WHITELIST: `Steve_99`**\nwhitelist: steve_99",
        );
        assert_eq!((text.as_str(), names), ("Welcome!", vec!["Steve_99".to_owned()]));
        let plain = "The whitelist: what a thing.";
        assert_eq!(split("a", plain), (plain.to_owned(), vec![]));
    }

    #[test]
    fn a_name_nobody_said_isnt_sent() {
        assert!(
            split("can you whitelist me?", "Sure!\nWHITELIST: PacificFish")
                .1
                .is_empty()
        );
        assert!(
            split("whitelist Steve", "WHITELIST: Steve_99").1.is_empty(),
            "nor half of one"
        );
    }

    #[test]
    fn someone_she_pings_isnt_whitelisted() {
        let said = "tag matt and nyerk for minecraft";
        let (text, names) = split(said, "@Matt @nyerk Hop to it!\nWHITELIST: Matt\nWHITELIST: nyerk");
        assert_eq!((text.as_str(), names), ("@Matt @nyerk Hop to it!", vec![]));
        let both = split(
            "whitelist Steve_99 and tell matt",
            "@matt Company's coming!\nWHITELIST: Steve_99",
        );
        assert_eq!(both.1, ["Steve_99"], "others still count");
    }

    #[test]
    fn only_so_many_and_only_real_names() {
        let said = "add ab abc abd abe abf and abcdefghijklmnopq";
        assert_eq!(split(said, "WHITELIST: ab, abcdefghijklmnopq").1, [""; 0]);
        assert_eq!(
            split(said, "WHITELIST: abc, abd\nWHITELIST: abe\nWHITELIST: abf").1,
            ["abc", "abd", "abe"]
        );
    }

    #[test]
    fn the_note_is_what_the_site_says() {
        let sent = r#"{"message": "Request sent for Steve_99 (Vanilla).\n You can join once it's approved."}"#;
        let sent = read(sent).unwrap();
        let refused = read(r#"{"error": "Too many requests."}"#).unwrap();
        assert_eq!(
            note(&[sent.clone(), refused.clone(), refused.clone()]),
            "Request sent for Steve\\_99 (Vanilla). You can join once it's approved.\nToo many requests.\n\
             Server address: `mc.pacificfish.ca`"
        );
        assert_eq!(
            note(&[refused]),
            "Too many requests.",
            "no address for someone who can't join"
        );
        assert_eq!(read("<html>Bad gateway</html>"), None);
        assert_eq!(read("{}"), None);
    }

    /// The real site, by hand: `cargo test real_site -- --ignored --nocapture`. The name is too short on purpose, so the
    /// site refuses it before anything is asked of the Minecraft server.
    #[tokio::test]
    #[ignore = "asks pacificfish.ca"]
    async fn real_site_takes_requests_from_the_bot() {
        let answer = send("ab").await.unwrap();
        assert!(answer.text.contains("3-16 letters") && !answer.good);
    }

    /// The real Gemini, by hand: `cargo test real_whitelist -- --ignored --nocapture`. Sends nothing to the site.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_whitelist_requests() {
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = crate::ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let system = crate::mentions::server_instructions();
        let today = "2026-03-02".parse().unwrap();
        let memory = crate::memory::Memory::default();
        let asked = "Recent messages in this channel, oldest first. They're context: answer only the last message.\n\
                     [Sam]: can I join the minecraft server?\n[you]: Gladly! What's your Minecraft username?\n\n";
        let mut wrong = Vec::new();
        for (chat, text, want) in [
            ("", "whitelist me pls my user is Steve_99", vec!["Steve_99"]),
            ("", "can you add xX_Bob_Xx to the mc server", vec!["xX_Bob_Xx"]),
            ("", "add notch and jeb_ to the whitelist", vec!["notch", "jeb_"]),
            (asked, "it's kayak_sam", vec!["kayak_sam"]),
            ("", "can you whitelist me on the minecraft server?", vec![]),
            ("", "take Steve_99 off the whitelist", vec![]),
            ("", "Steve_99 keeps blowing up my minecraft house", vec![]),
        ] {
            let prompt = format!("{chat}Sam says to you: {text}");
            let prompt = crate::memory::with_memory(&prompt, &memory, "Sam", today);
            let prompt = crate::music::wish::with_queue(&prompt, None);
            let answer = crate::ai::patiently(&gemini, &system, &prompt).await;
            let (_, names) = split(text, &answer);
            println!("\n> {text}\n{answer}\n  {names:?}");
            if names != want {
                wrong.push(text);
            }
        }
        assert!(wrong.is_empty(), "wrong: {wrong:?}");
    }
}
