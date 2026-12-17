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

    #[test]
    fn the_reply_is_one_link_a_line() {
        assert_eq!(reply_text(&["a".into(), "b".into()]), "a\nb");
    }
}
