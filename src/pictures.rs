//! Pictures for the AI (#73): the ones someone sends when they @-mention the bot, or that are in the message they reply
//! to. They're fetched through Discord's own image proxy, which makes them smaller and turns a GIF (which Gemini can't
//! read) into a still.

use std::sync::LazyLock;
use std::time::Duration;

use chrono::{DateTime, Utc};
use poise::serenity_prelude as serenity;
use serenity::futures::future::join_all;

use crate::ai::Picture;

/// At most this many pictures are read for one question.
pub const MAX_PICTURES: usize = 4;
/// The longest side she sees: enough to read a screenshot.
const LONGEST_SIDE: u32 = 1536;
/// A bigger file than this isn't sent (Gemini takes 20 MB for the whole request).
const MAX_BYTES: usize = 4 * 1024 * 1024;
/// What Gemini reads.
const READABLE: [&str; 3] = ["image/webp", "image/png", "image/jpeg"];

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("an HTTP client")
});

/// The links to a message's pictures. Discord only gives a size for what its proxy can show.
pub fn links(attachments: &[serenity::Attachment]) -> Vec<String> {
    let pictures = attachments
        .iter()
        .filter(|a| a.content_type.as_deref().is_some_and(|t| t.starts_with("image/")));
    pictures
        .filter_map(|a| Some(smaller(&a.proxy_url, a.width?, a.height?)))
        .collect()
}

/// The link to an embed's picture, through the same proxy.
pub fn embedded(picture: &serenity::EmbedImage) -> Option<String> {
    Some(smaller(picture.proxy_url.as_deref()?, picture.width?, picture.height?))
}

/// The proxy's link to a still WebP of the picture, no larger than [`LONGEST_SIDE`].
fn smaller(link: &str, width: u32, height: u32) -> String {
    let longest = width.max(height).max(1);
    let fit = |side: u32| match longest {
        ..=LONGEST_SIDE => side,
        _ => (u64::from(side) * u64::from(LONGEST_SIDE) / u64::from(longest)).max(1) as u32,
    };
    // The link carries a signature (`?ex=...`), and sometimes a stray `&` at its end.
    let link = link.trim_end_matches(['&', '?']);
    let join = if link.contains('?') { '&' } else { '?' };
    format!("{link}{join}format=webp&width={}&height={}", fit(width), fit(height))
}

/// Which pictures a question is about: its own and those of the message it replies to. If neither has any and it replies
/// to one of the bot's answers, the ones that answer was about, so "and what's behind it?" works.
pub fn about(own: Vec<String>, replied: Vec<String>, before: impl FnOnce() -> Vec<String>) -> Vec<String> {
    let mut all: Vec<String> = own.into_iter().chain(replied).collect();
    if all.is_empty() {
        all = before();
    }
    all.truncate(MAX_PICTURES);
    all
}

/// Whether a question talks about a picture.
pub fn names_picture(question: &str) -> bool {
    const WORDS: [&str; 9] = [
        "image",
        "picture",
        "pic",
        "photo",
        "screenshot",
        "meme",
        "drawing",
        "gif",
        "img",
    ];
    let question = question.to_lowercase();
    question
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| WORDS.contains(&w) || w.strip_suffix('s').is_some_and(|w| WORDS.contains(&w)))
}

/// A message in the recent chat, as far as pictures go.
pub struct Earlier {
    pub author: u64,
    pub at: DateTime<Utc>,
    pub links: Vec<String>,
}

/// The pictures a question without any is likely about: the latest in the chat (`recent`, newest first, at most an hour
/// old) if it talks about a picture, or those the asker posted right before it ("what's this?").
pub fn earlier(question: &str, asker: u64, now: DateTime<Utc>, recent: Vec<Earlier>) -> Vec<String> {
    let age = |m: &Earlier| (now - m.at).num_minutes();
    let just_posted = recent.first().is_some_and(|m| m.author == asker && age(m) < 2);
    let mut links = if names_picture(question) {
        let latest = recent
            .into_iter()
            .take_while(|m| age(m) < 60)
            .find(|m| !m.links.is_empty());
        latest.map(|m| m.links).unwrap_or_default()
    } else if just_posted {
        recent.into_iter().next().map(|m| m.links).unwrap_or_default()
    } else {
        Vec::new()
    };
    links.truncate(MAX_PICTURES);
    links
}

/// `prompt` with a line about where a picture came from when they didn't send one with the question: from [`earlier`]
/// (`found`), or nowhere.
pub fn with_earlier(prompt: String, found: bool) -> String {
    if found {
        format!(
            "{prompt}\n\n(They didn't send that with this message: it's the latest one posted in the channel, most likely \
             the one they mean. If the last message isn't about a picture at all, don't bring it up.)"
        )
    } else {
        format!(
            "{prompt}\n\n(No picture came with this. If they're asking you to look at one, say plainly that you can't see \
             it and that they should reply to it and ping you. Never play it off as blurry, small or far away.)"
        )
    }
}

/// Whose profile picture a question is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whose {
    /// The people it @-mentions (not the bot).
    Mentioned,
    Asker,
    Bot,
}

/// Reads whose profile pictures a question asks about: `None` if it isn't about one, and an empty list if it doesn't say
/// whose. `mentions`: whether it @-mentions anyone but the bot.
pub fn profile_pictures(question: &str, mentions: bool) -> Option<Vec<Whose>> {
    let text = question.to_lowercase().replace(['\'', '’'], "");
    let words: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |any: &[&str]| words.iter().any(|w| any.contains(w));
    let (mine, yours) = (has(&["my", "mine", "me", "i"]), has(&["your", "yours", "ur"]));
    let named = has(&["pfp", "pfps"])
        || words
            .windows(2)
            .any(|w| w[0] == "profile" && ["pic", "pics", "picture", "pictures", "photo", "image"].contains(&w[1]))
        // Avatar is also a film.
        || (has(&["avatar", "avatars"]) && (has(&["my", "your", "ur", "his", "her", "their"]) || mentions));
    if !named {
        return None;
    }
    let mut whose = Vec::new();
    if mentions {
        whose.push(Whose::Mentioned);
    }
    if yours {
        whose.push(Whose::Bot);
    }
    // "Do you like @Matt's pfp? I do": the "I" isn't about a picture once someone else is named.
    if has(&["my", "mine"]) || (mine && whose.is_empty()) {
        whose.push(Whose::Asker);
    }
    Some(whose)
}

/// The link to someone's profile picture: the one they set for this server, or their usual one. Never a GIF.
pub fn profile_link(user: &serenity::User, in_server: Option<(serenity::GuildId, &serenity::ImageHash)>) -> String {
    match in_server {
        Some((guild, hash)) => format!(
            "https://cdn.discordapp.com/guilds/{guild}/users/{}/avatars/{hash}.webp?size=1024",
            user.id
        ),
        None => user.static_face(),
    }
}

/// `prompt` with a line about the profile pictures, which come after the other pictures. `names`: whose they are.
pub fn with_profile_pictures(prompt: String, names: &[String]) -> String {
    match names {
        [] => format!(
            "{prompt}\n\n(They ask about a profile picture you can't see. Say so, and don't guess what's on it. You can \
             look at theirs, your own, or that of someone they @-mention.)"
        ),
        names => format!(
            "{prompt}\n\n(You can see the profile picture of {}, in that order, after any other pictures. Answer from \
             what's really in it.)",
            names.join(", then of ")
        ),
    }
}

/// Fetches the pictures, side by side. Returns the readable ones and how many couldn't be read.
pub async fn read(links: &[String]) -> (Vec<Picture>, usize) {
    let mut pictures = Vec::new();
    for picture in join_all(links.iter().map(|link| fetch(link))).await {
        match picture {
            Ok(picture) => pictures.push(picture),
            Err(why) => eprintln!("Couldn't read a picture: {why}"),
        }
    }
    let missing = links.len() - pictures.len();
    (pictures, missing)
}

async fn fetch(link: &str) -> Result<Picture, String> {
    // Without the link: it lets anyone see the picture.
    let failed = |e: reqwest::Error| e.without_url().to_string();
    let response = CLIENT.get(link).send().await.map_err(failed)?;
    let response = response.error_for_status().map_err(failed)?;
    let kind = response.headers().get(reqwest::header::CONTENT_TYPE);
    let kind = kind.and_then(|k| k.to_str().ok()).unwrap_or_default().to_owned();
    if response.content_length().is_some_and(|n| n > MAX_BYTES as u64) {
        return Err("too big".to_owned());
    }
    checked(&kind, response.bytes().await.map_err(failed)?.to_vec())
}

fn checked(kind: &str, data: Vec<u8>) -> Result<Picture, String> {
    match READABLE.iter().find(|r| **r == kind) {
        None => Err(format!("it came as {kind:?}")),
        Some(_) if data.is_empty() || data.len() > MAX_BYTES => Err(format!("{} bytes", data.len())),
        Some(mime) => Ok(Picture { mime, data }),
    }
}

/// `prompt` with a line about the pictures that come with it.
pub fn with_pictures(prompt: String, shown: usize, missing: usize) -> String {
    let count = |n: usize| {
        if n == 1 {
            "1 picture".to_owned()
        } else {
            format!("{n} pictures")
        }
    };
    let mut prompt = prompt;
    if shown > 0 {
        prompt += &format!(
            "\n\n(You can see {} that the last message is about. Answer from what's really in it, and if you can't \
             make something out, say so.)",
            count(shown)
        );
    }
    if missing > 0 {
        prompt += &format!(
            "\n\n(They also showed you {} that wouldn't open. Say so, and don't guess what's in it.)",
            count(missing)
        );
    }
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attachment(kind: &str, size: Option<(u32, u32)>) -> serenity::Attachment {
        serde_json::from_value(serde_json::json!({
            "id": "1", "filename": "a", "size": 10, "content_type": kind,
            "url": "https://cdn.discordapp.com/a?ex=1", "proxy_url": "https://media.discordapp.net/a?ex=1&",
            "width": size.map(|s| s.0), "height": size.map(|s| s.1),
        }))
        .unwrap()
    }

    #[test]
    fn only_pictures_count() {
        let all = [
            attachment("image/png", Some((100, 50))),
            attachment("video/mp4", Some((100, 50))),
            attachment("image/svg+xml", None),
            attachment("text/plain", None),
        ];
        assert_eq!(
            links(&all),
            ["https://media.discordapp.net/a?ex=1&format=webp&width=100&height=50"]
        );
    }

    #[test]
    fn big_pictures_are_made_smaller_in_proportion() {
        assert!(smaller("https://a/b", 3072, 1024).ends_with("/b?format=webp&width=1536&height=512"));
        assert!(smaller("https://a/b", 1, 40_000).ends_with("&width=1&height=1536"));
        assert!(smaller("https://a/b", 1536, 10).ends_with("&width=1536&height=10"));
    }

    #[test]
    fn a_question_is_about_its_own_pictures_first() {
        let v = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        assert_eq!(about(v(&["a"]), v(&["b"]), || v(&["c"])), ["a", "b"]);
        assert_eq!(about(v(&[]), v(&[]), || v(&["c"])), ["c"]);
        assert_eq!(
            about(v(&["a", "b", "c"]), v(&["d", "e"]), Vec::new),
            ["a", "b", "c", "d"]
        );
    }

    #[test]
    fn only_what_gemini_reads_is_sent() {
        assert_eq!(checked("image/webp", vec![1]).unwrap().mime, "image/webp");
        assert!(checked("image/gif", vec![1]).is_err());
        assert!(checked("text/html", vec![1]).is_err());
        assert!(checked("image/png", vec![]).is_err());
        assert!(checked("image/png", vec![0; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn the_ai_is_told_about_pictures_it_can_and_cant_see() {
        assert_eq!(with_pictures("q".into(), 0, 0), "q");
        let text = with_pictures("q".into(), 2, 1);
        assert!(text.starts_with("q\n") && text.contains("see 2 pictures") && text.contains("1 picture that wouldn't"));
    }

    #[test]
    fn a_picture_posted_just_before_counts() {
        let now: DateTime<Utc> = "2026-03-02T12:00:00Z".parse().unwrap();
        let message = |author: u64, minutes: i64, link: &str| Earlier {
            author,
            at: now - chrono::Duration::minutes(minutes),
            links: if link.is_empty() { vec![] } else { vec![link.to_owned()] },
        };
        let see = |question: &str, recent: Vec<Earlier>| earlier(question, 1, now, recent);
        let chat = || vec![message(2, 1, ""), message(2, 5, "new"), message(1, 9, "old")];
        assert_eq!(see("what does that image say?", chat()), ["new"]);
        assert_eq!(see("thoughts on those PICS", chat()), ["new"]);
        assert!(see("how are you?", chat()).is_empty(), "nobody asked about it");
        assert!(see("what's in the picture", vec![message(2, 61, "ages ago")]).is_empty());
        // Their own, a moment ago: no need to say "picture".
        assert_eq!(see("what's this?", vec![message(1, 1, "mine")]), ["mine"]);
        assert!(see("what's this?", vec![message(1, 3, "mine")]).is_empty());
        assert!(see("what's this?", vec![message(2, 1, "theirs")]).is_empty());
    }

    #[test]
    fn she_says_when_theres_no_picture() {
        assert!(with_earlier("q".into(), false).contains("can't see it"));
        assert!(with_earlier("q".into(), true).contains("latest one posted"));
        assert!(names_picture("this image?") && !names_picture("imagine that"));
    }

    #[test]
    fn a_question_says_whose_profile_picture() {
        use Whose::*;
        let whose = |question: &str| profile_pictures(question, false);
        assert_eq!(whose("what's my profile picture?"), Some(vec![Asker]));
        assert_eq!(whose("do I look good in this pfp"), Some(vec![Asker]));
        assert_eq!(whose("who drew your avatar?"), Some(vec![Bot]));
        assert_eq!(whose("is my pfp better than yours"), Some(vec![Bot, Asker]));
        assert_eq!(whose("what's Sam's pfp"), Some(vec![]));
        assert_eq!(whose("have you seen Avatar?"), None);
        assert_eq!(whose("what's my picture of?"), None);
        assert_eq!(profile_pictures("I love @Matt's pfp", true), Some(vec![Mentioned]));
        assert_eq!(
            profile_pictures("rank my pfp and @Matt's", true),
            Some(vec![Mentioned, Asker])
        );
    }

    #[test]
    fn the_servers_own_profile_picture_comes_first() {
        let user: serenity::User = serde_json::from_value(serde_json::json!({
            "id": "7", "username": "sam", "discriminator": "0", "global_name": null, "bot": false,
            "avatar": "a_00000000000000000000000000000001",
        }))
        .unwrap();
        let usual = profile_link(&user, None);
        assert!(usual.contains("/avatars/7/a_") && usual.contains(".webp"), "{usual}");
        let hash = "00000000000000000000000000000002".parse().unwrap();
        let here = profile_link(&user, Some((serenity::GuildId::new(9), &hash)));
        assert_eq!(
            here,
            format!("https://cdn.discordapp.com/guilds/9/users/7/avatars/{hash}.webp?size=1024")
        );
    }

    #[test]
    fn the_ai_is_told_whose_profile_pictures_it_sees() {
        let text = with_profile_pictures("q".into(), &["Matt".into(), "Sam".into()]);
        assert!(text.contains("profile picture of Matt, then of Sam, in that order"));
        assert!(with_profile_pictures("q".into(), &[]).contains("can't see"));
    }

    /// The real Gemini, by hand: `PICTURE=some.png cargo test real_picture -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_picture_is_seen() {
        use crate::ai::Model;
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = crate::ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let data = std::fs::read(std::env::var("PICTURE").expect("PICTURE")).unwrap();
        let picture = checked("image/png", data).unwrap();
        let system = format!(
            "{}{}{}",
            crate::mentions::PERSONALITY,
            crate::memory::INSTRUCTIONS,
            crate::music::wish::INSTRUCTIONS
        );
        for question in [
            "What do you think of this?",
            "what does the text say, and what shapes are there?",
        ] {
            let prompt = with_pictures(format!("Sam says to you: {question}"), 1, 0);
            let answer = gemini.generate(&system, &prompt, std::slice::from_ref(&picture)).await;
            println!("\n> {question}\n{}", answer.unwrap());
        }
        for question in [
            "what does that image say?",
            "can you read this screenshot for me",
            "I love taking pictures",
        ] {
            let prompt = with_earlier(format!("Sam says to you: {question}"), false);
            let answer = gemini.generate(&system, &prompt, &[]).await;
            println!("\n(no picture) > {question}\n{}", answer.unwrap());
        }
    }
}
