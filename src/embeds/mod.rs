//! Playable embeds for more sites (#35), the way X links work (#9): when someone posts a link to a post on Instagram,
//! TikTok, Reddit or Bluesky, the bot hides Discord's own preview and replies with the link through a "fixer" site,
//! whose preview Discord shows with playable video.
//!
//! Fixers come and go (Instagram keeps blocking them), so each one is a single constant below. Each was checked on a
//! real post on Dec 16. If one stops working, swap its domain. X stays in `src/x/`, with its Translate button.
//!
//! This file is the plain logic, tested without Discord: finding links and rewriting them. `discord.rs` does the calls.

pub mod discord;

/// At most this many links are fixed per message (Discord shows up to 5 previews on one message anyway).
pub const MAX_LINKS: usize = 4;
/// Instagram's fixer: a player card with the video and the author. (kkinstagram.com links to the bare video.)
pub const INSTAGRAM: &str = "uuinstagram.com";
/// Used when [`INSTAGRAM`] can't get a post: just the video or picture, without the author.
pub const INSTAGRAM_BACKUP: &str = "kkinstagram.com";
/// TikTok's fixer: FxTikTok. Its `vm.` and `vt.` subdomains take the short links from the app.
pub const TIKTOK: &str = "tnktok.com";
/// Reddit's fixer: vxReddit.
pub const REDDIT: &str = "vxreddit.com";
/// Bluesky's fixer: FxBluesky (from the fxtwitter people).
pub const BLUESKY: &str = "fxbsky.app";

/// The fixed links for the posts linked in a message, in order, without repeats. Left alone, as for X: links wrapped
/// in `<...>` (the poster asked Discord for no preview), links inside `||spoilers||`, and links already fixed.
pub fn find_links(content: &str) -> Vec<String> {
    let mut links: Vec<String> = Vec::new();
    for (i, part) in content.split("||").enumerate() {
        // Every other part is inside a spoiler.
        if i % 2 == 1 {
            continue;
        }
        for word in part.split_whitespace() {
            if let Some(link) = fix_link(word)
                && !links.contains(&link)
            {
                links.push(link);
            }
        }
    }
    links.truncate(MAX_LINKS);
    links
}

/// The bot's reply: one fixed link per line. Discord previews each.
pub fn reply_text(links: &[String]) -> String {
    links.join("\n")
}

/// Which site a fixed link is for ("Instagram", ...), or `None` if it isn't one of the fixers' links.
pub fn site(link: &str) -> Option<&'static str> {
    let rest = link.strip_prefix("https://")?;
    let host = rest.split('/').next()?;
    if host == INSTAGRAM || host == INSTAGRAM_BACKUP {
        Some("Instagram")
    } else if host == TIKTOK || host == format!("vm.{TIKTOK}") || host == format!("vt.{TIKTOK}") {
        Some("TikTok")
    } else if host == REDDIT {
        Some("Reddit")
    } else if host == BLUESKY {
        Some("Bluesky")
    } else {
        None
    }
}

/// Whether an Instagram fixer's answer has the post. When it couldn't get one, uuinstagram redirects to Instagram itself,
/// and Discord would show "Login • Instagram" (#101). kkinstagram redirects to the video or picture when it has it.
pub fn has_post(status: u16, redirect: Option<&str>, html: &str) -> bool {
    match status {
        200..=299 => meta_tags(html)
            .iter()
            .any(|(key, value)| matches!(key.as_str(), "og:video" | "og:image") && !value.trim().is_empty()),
        300..=399 => redirect
            .and_then(|to| reqwest::Url::parse(to).ok())
            .and_then(|to| {
                to.host_str()
                    .map(|h| h != "instagram.com" && !h.ends_with(".instagram.com"))
            })
            .unwrap_or(false),
        _ => false,
    }
}

/// What a post says, for the AI when someone tags the bot with a link (#49), from the preview tags of the fixer's
/// page at `link`: who posted it and the caption or title. `None` if the page has neither.
pub fn describe_page(link: &str, html: &str) -> Option<String> {
    let site = site(link)?;
    let meta = meta_tags(html);
    let get = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| meta.iter().find(|(key, value)| key == k && !value.trim().is_empty()))
            .map(|(_, value)| value.trim().to_owned())
    };
    let title = get(&["og:title", "twitter:title"]);
    let description = get(&["og:description", "twitter:description"]);
    // vxReddit puts the poster, the subreddit and the votes in the site name.
    let extra = if site == "Reddit" { get(&["og:site_name"]) } else { None };
    let mut out = format!("{site} post");
    if let Some(extra) = extra {
        out.push_str(&format!(" ({extra})"));
    }
    match (title, description) {
        (None, None) => return None,
        (Some(t), None) => out.push_str(&format!(": {t}")),
        (None, Some(d)) => out.push_str(&format!(": {d}")),
        (Some(t), Some(d)) => out.push_str(&format!(": {t}: {d}")),
    }
    Some(out)
}

/// The `<meta>` tags in a page, as (`property` or `name`, `content`), entities decoded.
fn meta_tags(html: &str) -> Vec<(String, String)> {
    let mut tags = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find("<meta") {
        rest = &rest[at + 5..];
        let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
        let key = attribute(tag, "property").or_else(|| attribute(tag, "name"));
        if let (Some(key), Some(content)) = (key, attribute(tag, "content")) {
            tags.push((key.to_ascii_lowercase(), decode_entities(&content)));
        }
    }
    tags
}

/// The value of `name="..."` (or `'...'`) inside a tag.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut search = tag;
    while let Some(at) = search.find(name) {
        let before = search[..at].chars().last();
        let after = search[at + name.len()..].trim_start();
        search = &search[at + name.len()..];
        if !matches!(before, Some(c) if c.is_whitespace()) {
            continue;
        }
        let Some(value) = after.strip_prefix('=') else { continue };
        let value = value.trim_start();
        let quote = value.chars().next()?;
        if quote != '"' && quote != '\'' {
            continue;
        }
        let value = &value[1..];
        return Some(value[..value.find(quote)?].to_owned());
    }
    None
}

/// HTML entities: the named ones that show up in captions, and numeric ones.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest[..rest.len().min(12)].find(';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A path segment worth passing on: no characters that could change the link's meaning.
fn plain(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-.@:".contains(c))
}

/// One word's fixed link, if it's a link to a post on one of the sites.
pub fn fix_link(word: &str) -> Option<String> {
    // The link starts the word, or follows a markdown link's `(` (so `<link>`, no preview, is skipped too).
    // Punctuation after it is dropped.
    let start = word.find("https://").or_else(|| word.find("http://"))?;
    if start > 0 && !word[..start].ends_with('(') {
        return None;
    }
    let link = word[start..].trim_end_matches([')', ']', '.', ',', '!', '?', '*', '~', '"', '\'', '>']);
    let rest = link.split_once("://")?.1;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.to_ascii_lowercase();
    let host = host
        .strip_prefix("www.")
        .or_else(|| host.strip_prefix("m."))
        .unwrap_or(&host);
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if !parts.iter().all(|p| plain(p)) {
        return None;
    }
    match host {
        "instagram.com" => instagram(&parts),
        "tiktok.com" => tiktok(&parts),
        "vm.tiktok.com" | "vt.tiktok.com" => {
            let code = parts.first()?;
            let sub = &host[..2];
            Some(format!("https://{sub}.{TIKTOK}/{code}/"))
        }
        "reddit.com" | "old.reddit.com" | "new.reddit.com" => reddit(&parts),
        "bsky.app" => match parts.as_slice() {
            ["profile", user, "post", id, ..] => Some(format!("https://{BLUESKY}/profile/{user}/post/{id}")),
            _ => None,
        },
        _ => None,
    }
}

/// `/p/ID`, `/reel/ID`, `/reels/ID`, `/tv/ID`, also after an account name (`/name/reel/ID`).
fn instagram(parts: &[&str]) -> Option<String> {
    let at = parts
        .iter()
        .take(2)
        .position(|p| matches!(*p, "p" | "reel" | "reels" | "tv"))?;
    let id = parts.get(at + 1)?;
    let kind = if parts[at] == "reels" { "reel" } else { parts[at] };
    Some(format!("https://{INSTAGRAM}/{kind}/{id}/"))
}

/// `/@name/video/ID` or `/@name/photo/ID`, and `/t/CODE` short links.
fn tiktok(parts: &[&str]) -> Option<String> {
    match parts {
        ["t", code, ..] => Some(format!("https://{TIKTOK}/t/{code}/")),
        [user, kind @ ("video" | "photo"), id, ..]
            if user.starts_with('@') && id.chars().all(|c| c.is_ascii_digit()) =>
        {
            Some(format!("https://{TIKTOK}/{user}/{kind}/{id}"))
        }
        _ => None,
    }
}

/// `/r/SUB/comments/ID[/slug[/comment]]`, `/r/SUB/s/CODE` share links, and the same under `/u/` or `/user/`.
fn reddit(parts: &[&str]) -> Option<String> {
    match parts {
        ["r" | "u" | "user", _, "comments" | "s", _, ..] => Some(format!("https://{REDDIT}/{}", parts.join("/"))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(word: &str) -> Option<String> {
        fix_link(word)
    }

    #[test]
    fn instagram_posts_and_reels() {
        let reel = Some("https://uuinstagram.com/reel/DDmBy_zRria/".to_owned());
        assert_eq!(fixed("https://www.instagram.com/reel/DDmBy_zRria/?igsh=abc123"), reel);
        assert_eq!(fixed("https://instagram.com/reels/DDmBy_zRria"), reel);
        assert_eq!(fixed("https://www.instagram.com/someone/reel/DDmBy_zRria/"), reel);
        assert_eq!(
            fixed("https://instagram.com/p/C1a2B3c4/"),
            Some("https://uuinstagram.com/p/C1a2B3c4/".into())
        );
        assert_eq!(
            fixed("https://instagram.com/tv/C1a2B3c4"),
            Some("https://uuinstagram.com/tv/C1a2B3c4/".into())
        );
        for not in [
            "https://instagram.com/someone",
            "https://instagram.com/reels/",
            "https://instagram.com/stories/x/1",
        ] {
            assert_eq!(fixed(not), None, "{not}");
        }
    }

    #[test]
    fn tiktok_videos_and_short_links() {
        assert_eq!(
            fixed("https://www.tiktok.com/@astrosamantha/video/7094190006482242821?is_from_webapp=1"),
            Some("https://tnktok.com/@astrosamantha/video/7094190006482242821".into())
        );
        assert_eq!(
            fixed("https://www.tiktok.com/@someone/photo/7094190006482242821"),
            Some("https://tnktok.com/@someone/photo/7094190006482242821".into())
        );
        assert_eq!(
            fixed("https://vm.tiktok.com/ZMabc123/"),
            Some("https://vm.tnktok.com/ZMabc123/".into())
        );
        assert_eq!(
            fixed("https://vt.tiktok.com/ZSabc123"),
            Some("https://vt.tnktok.com/ZSabc123/".into())
        );
        assert_eq!(
            fixed("https://www.tiktok.com/t/ZTabc123/"),
            Some("https://tnktok.com/t/ZTabc123/".into())
        );
        for not in [
            "https://www.tiktok.com/@someone",
            "https://tiktok.com/@someone/video/abc",
            "https://tiktok.com/someone/video/123",
            "https://vm.tiktok.com/",
        ] {
            assert_eq!(fixed(not), None, "{not}");
        }
    }

    #[test]
    fn reddit_posts_comments_and_share_links() {
        assert_eq!(
            fixed("https://www.reddit.com/r/IAmA/comments/z1c9z/i_am_barack_obama/"),
            Some("https://vxreddit.com/r/IAmA/comments/z1c9z/i_am_barack_obama".into())
        );
        assert_eq!(
            fixed("https://old.reddit.com/r/rust/comments/abc123"),
            Some("https://vxreddit.com/r/rust/comments/abc123".into())
        );
        assert_eq!(
            fixed("https://reddit.com/r/rust/s/AbC123"),
            Some("https://vxreddit.com/r/rust/s/AbC123".into())
        );
        assert_eq!(
            fixed("https://www.reddit.com/user/someone/comments/abc123/hi/"),
            Some("https://vxreddit.com/user/someone/comments/abc123/hi".into())
        );
        for not in [
            "https://www.reddit.com/r/rust/",
            "https://www.reddit.com/",
            "https://reddit.com/r/rust/wiki/x/y",
        ] {
            assert_eq!(fixed(not), None, "{not}");
        }
    }

    #[test]
    fn bluesky_posts() {
        assert_eq!(
            fixed("https://bsky.app/profile/bsky.app/post/3n4sxk6gikc2n"),
            Some("https://fxbsky.app/profile/bsky.app/post/3n4sxk6gikc2n".into())
        );
        assert_eq!(
            fixed("https://bsky.app/profile/did:plc:z72i7hdynmk6r22z27h6tvur/post/3n4sxk6gikc2n"),
            Some("https://fxbsky.app/profile/did:plc:z72i7hdynmk6r22z27h6tvur/post/3n4sxk6gikc2n".into())
        );
        assert_eq!(fixed("https://bsky.app/profile/bsky.app"), None);
    }

    #[test]
    fn other_sites_and_lookalikes_are_left_alone() {
        for not in [
            "https://x.com/someone/status/1",
            "https://uuinstagram.com/reel/DDmBy_zRria/",
            "https://notinstagram.com/reel/DDmBy_zRria/",
            "https://instagram.com.evil.example/reel/DDmBy_zRria/",
            "instagram.com/reel/DDmBy_zRria/",
            "ftp://instagram.com/reel/DDmBy_zRria/",
            "word-https://instagram.com/reel/DDmBy_zRria/",
        ] {
            assert_eq!(fixed(not), None, "{not}");
        }
    }

    #[test]
    fn odd_characters_in_the_path_are_refused() {
        assert_eq!(fixed("https://instagram.com/reel/abc%2F..%2F"), None);
        assert_eq!(fixed("https://bsky.app/profile/a/post/x\"onclick"), None);
    }

    #[test]
    fn punctuation_and_markdown_around_a_link_are_ignored() {
        let reel = Some("https://uuinstagram.com/reel/DDmBy_zRria/".to_owned());
        assert_eq!(fixed("https://instagram.com/reel/DDmBy_zRria/)."), reel);
        assert_eq!(fixed("[this](https://instagram.com/reel/DDmBy_zRria/)"), reel);
        assert_eq!(fixed("https://instagram.com/reel/DDmBy_zRria!"), reel);
    }

    #[test]
    fn finds_each_link_once_skipping_spoilers_and_no_preview_links() {
        let text = "look https://instagram.com/reel/A1 and https://www.instagram.com/reel/A1/ \
                    <https://instagram.com/reel/B2> ||https://instagram.com/reel/C3|| \
                    https://bsky.app/profile/a.b/post/xyz";
        assert_eq!(
            find_links(text),
            [
                "https://uuinstagram.com/reel/A1/",
                "https://fxbsky.app/profile/a.b/post/xyz"
            ]
        );
    }

    #[test]
    fn at_most_four_links() {
        let text: Vec<String> = (0..6).map(|i| format!("https://instagram.com/p/P{i}/")).collect();
        assert_eq!(find_links(&text.join(" ")).len(), MAX_LINKS);
    }

    // The answers the fixers gave on Dec 24, 2026.
    #[test]
    fn knows_when_an_instagram_fixer_has_the_post() {
        let video = r#"<meta property="og:video" content="/videos/DhUCDfPO1x8/1"/>"#;
        let picture = r#"<meta property="og:image" content="/images/BsOGulcndj-/1"/>"#;
        assert!(has_post(200, None, video));
        assert!(has_post(200, None, picture));
        assert!(has_post(
            302,
            Some("https://instagram.fgpb3-1.fna.fbcdn.net/o1/v/a.mp4?x=1"),
            ""
        ));
        assert!(has_post(302, Some("https://scontent.cdninstagram.com/o1/v/a.mp4"), ""));

        assert!(
            !has_post(302, Some("https://instagram.com/reel/DhUCDfPO1x8/"), ""),
            "gave up"
        );
        assert!(!has_post(302, Some("https://www.instagram.com/accounts/login/"), ""));
        assert!(!has_post(302, Some("/login"), ""));
        assert!(!has_post(302, None, ""));
        assert!(!has_post(200, None, "<title>Login • Instagram</title>"));
        assert!(!has_post(504, None, video));
    }

    #[test]
    fn knows_which_site_a_fixed_link_is_for() {
        assert_eq!(site("https://kkinstagram.com/reel/A1/"), Some("Instagram"));
        assert_eq!(site("https://uuinstagram.com/reel/A1/"), Some("Instagram"));
        assert_eq!(site("https://tnktok.com/@a/video/1"), Some("TikTok"));
        assert_eq!(site("https://vm.tnktok.com/ZM1/"), Some("TikTok"));
        assert_eq!(site("https://vxreddit.com/r/a/comments/b"), Some("Reddit"));
        assert_eq!(site("https://fxbsky.app/profile/a/post/b"), Some("Bluesky"));
        assert_eq!(site("https://instagram.com/reel/A1/"), None);
        assert_eq!(site("https://uuinstagram.com.evil.example/reel/A1/"), None);
        assert_eq!(site("https://notvxreddit.com/r/a/comments/b"), None);
        assert_eq!(site("https://evil.fxbsky.app/profile/a/post/b"), None);
    }

    // The tags the fixers' real pages had on Dec 19, 2026.
    #[test]
    fn describes_a_post_from_the_fixers_preview() {
        let tiktok = r#"<meta property="og:site_name" content="fxTikTok"/>
            <meta property="og:title" content="Samantha Cristoforetti (@astrosamantha)"/>
            <meta property="og:description" content="Back on the International Space Station!&#x1F64B; #SpaceTok"/>"#;
        assert_eq!(
            describe_page("https://tnktok.com/@astrosamantha/video/1", tiktok).unwrap(),
            "TikTok post: Samantha Cristoforetti (@astrosamantha): Back on the International Space Station!🙋 #SpaceTok"
        );
        let reddit = r#"<meta property="og:site_name" content="u/PresidentObama on r/IAmA - ⬆️ 216183" />
            <meta property="og:title" content="I am Barack Obama, President of the United States -- AMA" />"#;
        assert_eq!(
            describe_page("https://vxreddit.com/r/IAmA/comments/z1c9z", reddit).unwrap(),
            "Reddit post (u/PresidentObama on r/IAmA - ⬆️ 216183): I am Barack Obama, President of the United \
             States -- AMA"
        );
        let instagram = r#"<meta name="twitter:title" content="@sunshinenateastro"/>
            <meta property="og:site_name" content="InstaFix"/>"#;
        assert_eq!(
            describe_page("https://uuinstagram.com/reel/A1/", instagram).unwrap(),
            "Instagram post: @sunshinenateastro"
        );
        assert_eq!(
            describe_page("https://uuinstagram.com/reel/A1/", "<html>nothing</html>"),
            None
        );
        let empty_og = r#"<meta property="og:title" content=" "><meta name="twitter:title" content="@someone">"#;
        assert_eq!(
            describe_page("https://uuinstagram.com/reel/A1/", empty_og).unwrap(),
            "Instagram post: @someone",
            "an empty tag falls back to the next"
        );
        assert_eq!(
            describe_page("https://example.com/", tiktok),
            None,
            "not a fixer's link"
        );
    }

    #[test]
    fn reads_meta_tags_however_they_are_written() {
        let html = r#"<meta content='Tom &amp; Jerry &quot;live&quot; &lt;3' property='og:title'>
            <meta data-name="x" name="og:description" content="it&#39;s &bogus; & fine">
            <meta property="og:empty" content="">"#;
        assert_eq!(
            meta_tags(html),
            [
                ("og:title".to_owned(), "Tom & Jerry \"live\" <3".to_owned()),
                ("og:description".to_owned(), "it's &bogus; & fine".to_owned()),
                ("og:empty".to_owned(), String::new()),
            ]
        );
    }

    #[test]
    fn the_reply_is_one_link_a_line() {
        assert_eq!(reply_text(&["a".into(), "b".into()]), "a\nb");
    }
}
