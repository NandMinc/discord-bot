//! X (Twitter) links (#9): when someone posts a link to a post on x.com or twitter.com, the bot hides Discord's own
//! preview of it and replies with the same post through fxtwitter, whose preview Discord shows with playable video
//! and every image. A post that isn't in English also gets a **Translate** button, which shows the English text
//! privately to whoever presses it.
//!
//! Nathan's decisions (Dec 16): rewrite the link for now (a custom-built post may come later); translation through
//! fxtwitter's free API, no key. This file is the plain logic, tested without Discord or the network: finding links,
//! the reply, and reading fxtwitter's answers. `discord.rs` does the calls.

pub mod discord;

use serde_json::Value;

/// At most this many links are fixed per message (Discord shows up to 5 previews on one message anyway).
pub const MAX_LINKS: usize = 4;
/// The fixer the bot's replies link to.
pub const FIXER: &str = "fxtwitter.com";
/// The button's ID prefix; the post's number follows. Buttons work across restarts: nothing is kept in memory.
pub const TRANSLATE_PREFIX: &str = "x-translate:";
/// Discord's limit for a message.
const DISCORD_LIMIT: usize = 2000;

/// A link to one post.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Post {
    /// The account name in the link (`i` for links that don't name one).
    pub user: String,
    /// The post's number.
    pub id: u64,
}

/// The posts linked in a message, in order, without repeats. Skipped: links wrapped in `<...>` (the poster asked
/// Discord for no preview) and links inside `||spoilers||`, as well as links that already go through a fixer.
pub fn find_posts(content: &str) -> Vec<Post> {
    let mut posts: Vec<Post> = Vec::new();
    let mut in_spoiler = false;
    for (i, part) in content.split("||").enumerate() {
        if i > 0 {
            in_spoiler = !in_spoiler;
        }
        if in_spoiler {
            continue;
        }
        for word in part.split_whitespace() {
            if word.starts_with('<') {
                continue;
            }
            if let Some(post) = parse_link(word)
                && !posts.iter().any(|p| p.id == post.id)
            {
                posts.push(post);
            }
        }
    }
    posts.truncate(MAX_LINKS);
    posts
}

/// One link, if it's a post on x.com or twitter.com.
fn parse_link(word: &str) -> Option<Post> {
    let rest = word.strip_prefix("https://").or_else(|| word.strip_prefix("http://"))?;
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let host = host
        .strip_prefix("www.")
        .or_else(|| host.strip_prefix("mobile."))
        .unwrap_or(&host);
    if host != "x.com" && host != "twitter.com" {
        return None;
    }
    let path = path.split(['?', '#']).next()?;
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    // user/status/ID[/photo/1 ...] or i/web/status/ID
    let (user, id) = match parts.as_slice() {
        ["i", "web", "status", id, ..] => ("i", *id),
        [user, "status" | "statuses", id, ..] => (*user, *id),
        _ => return None,
    };
    let id: u64 = id.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok()?;
    let valid_user = !user.is_empty() && user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid_user || id == 0 {
        return None;
    }
    Some(Post {
        user: user.to_owned(),
        id,
    })
}

/// The fixed link for a post.
pub fn fixed_link(post: &Post) -> String {
    format!("https://{FIXER}/{}/status/{}", post.user, post.id)
}

/// The bot's reply: one fixed link per line. Discord previews each.
pub fn reply_text(posts: &[Post]) -> String {
    posts.iter().map(fixed_link).collect::<Vec<_>>().join("\n")
}

/// fxtwitter's API address for a post, optionally translated into `lang`.
pub fn api_url(id: u64, lang: Option<&str>) -> String {
    match lang {
        Some(lang) => format!("https://api.fxtwitter.com/i/status/{id}/{lang}"),
        None => format!("https://api.fxtwitter.com/i/status/{id}"),
    }
}

/// What the bot needs from fxtwitter's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Info {
    /// The post's language code as X detected it (`en`, `ja`, ...), if any.
    pub lang: Option<String>,
    /// The translation, when one was asked for: its text and the language it came from.
    pub translation: Option<(String, String)>,
}

/// Reads fxtwitter's JSON answer. `None` if it isn't a post (missing, deleted, private).
pub fn parse_info(json: &Value) -> Option<Info> {
    if json.get("code").and_then(Value::as_u64) != Some(200) {
        return None;
    }
    let tweet = json.get("tweet")?;
    let lang = tweet.get("lang").and_then(Value::as_str).map(str::to_owned);
    let translation = tweet.get("translation").and_then(|t| {
        let text = t.get("text")?.as_str()?.to_owned();
        let from = t
            .get("source_lang_en")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| t.get("source_lang").and_then(Value::as_str))
            .unwrap_or("another language")
            .to_owned();
        Some((text, from))
    });
    Some(Info { lang, translation })
}

/// What a post says, for the AI when someone tags the bot with a link (#49): its author, text, media and any quoted
/// post, from fxtwitter's JSON answer. `None` if it isn't a post (missing, deleted, private).
pub fn describe(json: &Value) -> Option<String> {
    if json.get("code").and_then(Value::as_u64) != Some(200) {
        return None;
    }
    let mut text = describe_tweet(json.get("tweet")?, "X post")?;
    if let Some(quote) = json["tweet"]
        .get("quote")
        .and_then(|q| describe_tweet(q, "quoting a post"))
    {
        text.push_str(&format!(" ({quote})"));
    }
    Some(text)
}

/// "{what} by Name (@handle): text [2 photos, a video]".
fn describe_tweet(tweet: &Value, what: &str) -> Option<String> {
    let author = tweet.get("author")?;
    let name = author.get("name").and_then(Value::as_str).unwrap_or("someone");
    let handle = author.get("screen_name").and_then(Value::as_str).unwrap_or("?");
    let body = tweet.get("text").and_then(Value::as_str).unwrap_or("").trim();
    let count = |kind: &str| tweet["media"][kind].as_array().map_or(0, Vec::len);
    let media: Vec<String> = [("photo", count("photos")), ("video", count("videos"))]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(kind, n)| {
            if n == 1 {
                format!("a {kind}")
            } else {
                format!("{n} {kind}s")
            }
        })
        .collect();
    let mut out = format!("{what} by {name} (@{handle}): {body}");
    if !media.is_empty() {
        out.push_str(&format!(" [{}]", media.join(", ")));
    }
    Some(out)
}

/// Whether a post in `lang` gets a Translate button. X uses codes like `zxx` (no text), `und` (undetermined) and
/// `qme`/`qam`/`qht`/`qst` (only media, mentions, hashtags or links) for posts with nothing to translate.
pub fn needs_translation(lang: Option<&str>) -> bool {
    match lang {
        None => false,
        Some(lang) => {
            let lang = lang.to_ascii_lowercase();
            !(lang == "en" || lang.starts_with("en-") || lang == "zxx" || lang == "und" || lang.starts_with('q'))
        }
    }
}

/// The private message the Translate button shows.
pub fn translation_text(info: Option<&Info>) -> String {
    let text = match info.and_then(|i| i.translation.as_ref()) {
        Some((text, from)) => format!("**Translated from {from}:**\n{text}"),
        None => "Couldn't get a translation for that post right now: it may have been deleted, or the translation \
                 service is busy."
            .to_owned(),
    };
    if text.chars().count() <= DISCORD_LIMIT {
        return text;
    }
    let mut cut: String = text.chars().take(DISCORD_LIMIT - 1).collect();
    cut.push('…');
    cut
}

/// The post number in a Translate button's ID.
pub fn translate_button_post(custom_id: &str) -> Option<u64> {
    custom_id.strip_prefix(TRANSLATE_PREFIX)?.parse().ok()
}

/// The label for the button of post `index` (counting from 0) out of `total` that get one.
pub fn button_label(index: usize, total: usize) -> String {
    if total == 1 {
        "Translate".to_owned()
    } else {
        format!("Translate {}", index + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn post(user: &str, id: u64) -> Post {
        Post { user: user.into(), id }
    }

    #[test]
    fn finds_post_links_on_x_and_twitter() {
        let text = "look https://x.com/jack/status/20 and https://twitter.com/Some_One/status/123?s=20&t=abc \
                    and https://mobile.twitter.com/a/status/5/photo/1 https://www.x.com/b/statuses/6#m \
                    https://x.com/i/web/status/7";
        assert_eq!(
            find_posts(text),
            vec![post("jack", 20), post("Some_One", 123), post("a", 5), post("b", 6)],
            "at most {MAX_LINKS}, in order"
        );
        assert_eq!(find_posts("https://x.com/i/web/status/7"), vec![post("i", 7)]);
        assert_eq!(find_posts("https://X.com/jack/status/20"), vec![post("jack", 20)]);
    }

    #[test]
    fn ignores_what_isnt_a_post_or_was_asked_not_to_preview() {
        for text in [
            "https://x.com/jack",
            "https://x.com/jack/likes",
            "https://x.com/jack/status/",
            "https://x.com/jack/status/abc",
            "https://notx.com/jack/status/1",
            "https://x.com.evil.example/jack/status/1",
            "https://fxtwitter.com/jack/status/1",
            "https://vxtwitter.com/jack/status/1",
            "<https://x.com/jack/status/1>",
            "||https://x.com/jack/status/1||",
            "x.com/jack/status/1",
            "https://x.com/ja-ck/status/1",
        ] {
            assert_eq!(find_posts(text), vec![], "{text}");
        }
        assert_eq!(
            find_posts("||spoiler https://x.com/a/status/1|| visible https://x.com/b/status/2"),
            vec![post("b", 2)]
        );
    }

    #[test]
    fn the_same_post_twice_is_fixed_once() {
        assert_eq!(
            find_posts("https://x.com/a/status/1 https://twitter.com/a/status/1?s=1"),
            vec![post("a", 1)]
        );
    }

    #[test]
    fn rewrites_to_fxtwitter() {
        assert_eq!(fixed_link(&post("jack", 20)), "https://fxtwitter.com/jack/status/20");
        assert_eq!(
            reply_text(&[post("a", 1), post("b", 2)]),
            "https://fxtwitter.com/a/status/1\nhttps://fxtwitter.com/b/status/2"
        );
        assert_eq!(api_url(20, None), "https://api.fxtwitter.com/i/status/20");
        assert_eq!(api_url(20, Some("en")), "https://api.fxtwitter.com/i/status/20/en");
    }

    // Shaped like fxtwitter's real answers (checked Dec 16, 2026 against api.fxtwitter.com/i/status/20/es).
    #[test]
    fn reads_fxtwitters_answer() {
        let answer = json!({
            "code": 200, "message": "OK",
            "tweet": {
                "id": "1", "text": "こんにちは", "lang": "ja",
                "translation": {"text": "Hello", "source_lang": "ja", "target_lang": "en",
                                "source_lang_en": "Japanese", "provider": "grok"}
            }
        });
        assert_eq!(
            parse_info(&answer),
            Some(Info {
                lang: Some("ja".into()),
                translation: Some(("Hello".into(), "Japanese".into()))
            })
        );
        let untranslated = json!({"code": 200, "tweet": {"text": "hi", "lang": "en"}});
        assert_eq!(
            parse_info(&untranslated),
            Some(Info {
                lang: Some("en".into()),
                translation: None
            })
        );
        let no_name = json!({"code": 200, "tweet": {"lang": "fr", "translation": {"text": "Hi", "source_lang": "fr", "source_lang_en": ""}}});
        assert_eq!(
            parse_info(&no_name).unwrap().translation,
            Some(("Hi".into(), "fr".into()))
        );
        assert_eq!(parse_info(&json!({"code": 404, "message": "NOT_FOUND"})), None);
        assert_eq!(parse_info(&json!({"unexpected": true})), None);
    }

    // Shaped like fxtwitter's real answer for api.fxtwitter.com/i/status/20 (checked Dec 19, 2026), plus its
    // `media` and `quote` fields.
    #[test]
    fn describes_a_post_for_the_ai() {
        let answer = json!({
            "code": 200, "message": "OK",
            "tweet": {"text": "just setting up my twttr", "author": {"name": "jack", "screen_name": "jack"}}
        });
        assert_eq!(
            describe(&answer).unwrap(),
            "X post by jack (@jack): just setting up my twttr"
        );
        let rich = json!({
            "code": 200,
            "tweet": {
                "text": "look", "author": {"name": "A", "screen_name": "a"},
                "media": {"photos": [{}, {}], "videos": [{}]},
                "quote": {"text": "original", "author": {"name": "B", "screen_name": "b"}}
            }
        });
        assert_eq!(
            describe(&rich).unwrap(),
            "X post by A (@a): look [2 photos, a video] (quoting a post by B (@b): original)"
        );
        assert_eq!(describe(&json!({"code": 404, "message": "NOT_FOUND"})), None);
        assert_eq!(describe(&json!({"code": 200, "tweet": {"text": "no author"}})), None);
    }

    #[test]
    fn only_posts_with_foreign_text_get_a_button() {
        for lang in ["ja", "fr", "es", "pt-BR", "zh"] {
            assert!(needs_translation(Some(lang)), "{lang}");
        }
        for lang in ["en", "EN", "en-GB", "zxx", "und", "qme", "qht", "qam", "qst"] {
            assert!(!needs_translation(Some(lang)), "{lang}");
        }
        assert!(!needs_translation(None));
    }

    #[test]
    fn the_translation_message_fits_discord_and_explains_failures() {
        let info = Info {
            lang: Some("ja".into()),
            translation: Some(("x".repeat(3000), "Japanese".into())),
        };
        let text = translation_text(Some(&info));
        assert!(text.starts_with("**Translated from Japanese:**\n"));
        assert_eq!(text.chars().count(), 2000);
        assert!(translation_text(None).starts_with("Couldn't get a translation"));
    }

    #[test]
    fn button_ids_round_trip() {
        let id = format!("{TRANSLATE_PREFIX}1234567890123456789");
        assert!(id.len() <= 100, "Discord's limit for a button ID");
        assert_eq!(translate_button_post(&id), Some(1234567890123456789));
        assert_eq!(translate_button_post("x-translate:abc"), None);
        assert_eq!(translate_button_post("other:1"), None);
        assert_eq!(button_label(0, 1), "Translate");
        assert_eq!(button_label(1, 3), "Translate 2");
    }
}
