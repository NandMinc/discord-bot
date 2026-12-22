//! Pictures from the web (#81): "@bot show me a picture of apples" and `/img apples`. One picture at a time, with buttons
//! to scroll. `search.rs` finds them, `discord.rs` shows them.
//!
//! Like music (`src/music/wish.rs`), the AI that answers mentions names the search on a hidden line of its answer, so it
//! costs no second request.

pub mod discord;
pub mod search;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const GOOGLE: &str = "Google Images";
const OPENVERSE: &str = "Openverse";
const SOURCES: [&str; 2] = [GOOGLE, OPENVERSE];
const MARK: &str = "IMAGE:";
/// A longer search than this is cut.
pub const MAX_QUERY_CHARS: usize = 100;
/// The most pictures to scroll through.
pub const MAX_IMAGES: usize = 20;
/// How many messages keep working buttons. The oldest stop first.
const MAX_GALLERIES: usize = 200;
/// What the buttons' IDs start with.
const BUTTON: &str = "img:";

/// Added to the AI's instructions. Check a change with `real_picture_requests` below.
pub const INSTRUCTIONS: &str = "

PICTURES FROM THE WEB:

You can find pictures on the web and show them. When the last message asks you to show, find, send or pull up a picture
of something, write your short reply, then a line starting with IMAGE: and what to search for, nothing else on it.
Without that line, no picture is shown.

Someone says: show me a picture of apples
You write:
Fresh from the orchard!
IMAGE: apples

Someone says: can you pull up some pics of the northern lights
You write:
Ooh, the sky's own lantern rite!
IMAGE: northern lights

The chat was about the Eiffel Tower, and someone says: show me what it looks like
You write:
Feast your eyes!
IMAGE: Eiffel Tower

Someone says: what's in this picture?
You write what you see in it, without an IMAGE: line.

- One IMAGE: line at most, with a few plain words. If they say 'it' or 'that', use the recent messages to name the thing.
- Only when they want to be SHOWN a picture. Talking about a picture, or about one they sent, needs no line.
- Several pictures come up and they can scroll through them, so don't describe what's in them.
- People's profile pictures aren't on the web: no line for those.
- You find pictures, you can't draw or make them. Asked to draw something, say so, and offer to look for one.
- Nothing sexual or gory: turn that down, without a line.";

/// Splits the AI's answer into what people see and what to search for.
pub fn split(answer: &str) -> (String, Option<String>) {
    let mut query = None;
    let mut seen = Vec::new();
    for line in answer.lines() {
        // Models like to dress lines up: bullets, bold, code.
        let bare = line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '-' | '•' | '>'));
        match bare.get(..MARK.len()) {
            Some(mark) if mark.eq_ignore_ascii_case(MARK) => {
                query = query.or_else(|| tidy(&bare[MARK.len()..]));
            }
            _ => seen.push(line),
        }
    }
    if query.is_some() {
        seen.retain(|line| line.trim() != "```"); // left over when the line was in a code block
    }
    (seen.join("\n").trim().to_owned(), query)
}

/// A search in plain words, or `None` if nothing is left of it.
pub fn tidy(query: &str) -> Option<String> {
    let query = query.split_whitespace().collect::<Vec<_>>().join(" ");
    let query = query.trim_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '"'));
    let query: String = query.chars().take(MAX_QUERY_CHARS).collect();
    (!query.is_empty()).then_some(query)
}

/// One picture that was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub title: String,
    /// The page it's on.
    pub page: String,
    /// The picture itself, on that page's site. Some sites don't let others show it.
    pub full: String,
    /// A small copy that always works.
    pub small: String,
    /// The site or the photographer.
    pub credit: String,
}

/// What a search found.
#[derive(Debug, PartialEq, Eq)]
pub struct Gallery {
    pub query: String,
    /// Where they were found, like "Google Images".
    pub source: &'static str,
    pub images: Vec<Image>,
}

impl Gallery {
    /// The line under a picture.
    fn footer(&self, index: usize) -> String {
        let place = format!("{}/{} · {}", index + 1, self.images.len(), self.source);
        match self.images[index].credit.as_str() {
            "" => place,
            credit => format!("{place} · {}", crate::mentions::shorten(credit, 100)),
        }
    }
}

/// Whether a line is [`Gallery::footer`]: how these messages are recognised, after a restart too.
fn is_footer(line: &str) -> bool {
    let mut parts = line.split(" · ");
    let place = parts.next().and_then(|p| p.split_once('/'));
    place.is_some_and(|(n, of)| n.parse::<usize>().is_ok() && of.parse::<usize>().is_ok())
        && parts.next().is_some_and(|source| SOURCES.contains(&source))
}

/// The searches whose buttons still work, and the key for new ones. Kept in memory: after a restart the old buttons say
/// so.
pub struct Images {
    serpapi_key: Option<String>,
    galleries: Mutex<VecDeque<(u64, Arc<Gallery>)>>,
}

impl Images {
    pub fn new(serpapi_key: Option<String>) -> Self {
        Self {
            serpapi_key,
            galleries: Mutex::default(),
        }
    }

    /// Keeps a gallery for its buttons. The ID is random, so a button from before a restart can't open a newer one.
    fn keep(&self, gallery: Arc<Gallery>) -> u64 {
        let id = rand::random();
        let mut galleries = self.galleries.lock().unwrap();
        galleries.push_back((id, gallery));
        if galleries.len() > MAX_GALLERIES {
            galleries.pop_front();
        }
        id
    }

    fn get(&self, id: u64) -> Option<Arc<Gallery>> {
        let galleries = self.galleries.lock().unwrap();
        galleries.iter().find(|(i, _)| *i == id).map(|(_, g)| g.clone())
    }
}

/// The pictures before and after this one, going around at the ends.
fn neighbours(index: usize, count: usize) -> (usize, usize) {
    ((index + count - 1) % count, (index + 1) % count)
}

fn button_id(gallery: u64, index: usize, way: char) -> String {
    // `way` only keeps the two IDs apart when there are two pictures: Discord refuses the same ID twice.
    format!("{BUTTON}{gallery}:{index}:{way}")
}

/// The gallery and picture a button asks for. `None`: not one of these buttons.
fn read_button(id: &str) -> Option<(u64, usize)> {
    let mut parts = id.strip_prefix(BUTTON)?.split(':');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gallery(count: usize) -> Arc<Gallery> {
        let image = |n: usize| Image {
            title: format!("Apple {n}"),
            page: "https://example.com".into(),
            full: "https://example.com/a.jpg".into(),
            small: "https://example.com/s.jpg".into(),
            credit: if n == 0 { "Orchard Weekly".into() } else { String::new() },
        };
        Arc::new(Gallery {
            query: "apples".into(),
            source: "Google Images",
            images: (0..count).map(image).collect(),
        })
    }

    #[test]
    fn the_search_is_taken_out_of_the_answer() {
        assert_eq!(
            split("Fresh!\n- **image: `red  apples`**"),
            ("Fresh!".to_owned(), Some("red apples".to_owned()))
        );
        assert_eq!(split("```\nIMAGE: apples\n```"), (String::new(), Some("apples".into())));
        let plain = "What an image: lovely.\n```\ncode\n```";
        assert_eq!(split(plain), (plain.to_owned(), None));
    }

    #[test]
    fn only_the_first_search_counts_and_an_empty_one_is_none() {
        assert_eq!(
            split("IMAGE: apples\nIMAGE: pears"),
            (String::new(), Some("apples".into()))
        );
        assert_eq!(split("Hm.\nIMAGE: "), ("Hm.".to_owned(), None));
        assert_eq!(tidy(&"é".repeat(500)).unwrap().chars().count(), MAX_QUERY_CHARS);
    }

    #[test]
    fn scrolling_goes_around() {
        assert_eq!(neighbours(0, 3), (2, 1));
        assert_eq!(neighbours(2, 3), (1, 0));
        assert_eq!(neighbours(0, 1), (0, 0));
    }

    #[test]
    fn buttons_find_their_picture() {
        assert_eq!(read_button(&button_id(u64::MAX, 7, 'n')), Some((u64::MAX, 7)));
        assert_ne!(button_id(1, 1, 'p'), button_id(1, 1, 'n'));
        for other in ["translate:1:2", "img:", "img:x:1", "img:1"] {
            assert_eq!(read_button(other), None, "{other}");
        }
    }

    #[test]
    fn the_oldest_buttons_stop_first() {
        let images = Images::new(None);
        let first = images.keep(gallery(1));
        let second = images.keep(gallery(2));
        for _ in 0..MAX_GALLERIES - 1 {
            images.keep(gallery(1));
        }
        assert_eq!(images.get(first), None);
        assert_eq!(images.get(second), Some(gallery(2)));
    }

    #[test]
    fn the_footer_says_where_it_is_from() {
        assert_eq!(gallery(2).footer(0), "1/2 · Google Images · Orchard Weekly");
        assert_eq!(gallery(2).footer(1), "2/2 · Google Images");
        assert!(is_footer(&gallery(2).footer(0)) && is_footer(&gallery(1).footer(0)));
        assert!(is_footer("3/20 · Openverse · mc559, CC BY 2.0"));
        for other in ["", "Google Images", "1/2", "1/2 · Spotify", "a/b · Openverse"] {
            assert!(!is_footer(other), "{other}");
        }
    }

    /// The real Gemini, by hand: `cargo test real_picture_requests -- --ignored --nocapture`. Searches for nothing.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_picture_requests() {
        use crate::ai::Model;
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = crate::ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let system = format!(
            "{}{}{}{}{INSTRUCTIONS}{}",
            crate::mentions::PERSONALITY,
            crate::memory::INSTRUCTIONS,
            crate::pings::INSTRUCTIONS,
            crate::whitelist::INSTRUCTIONS,
            crate::music::wish::INSTRUCTIONS
        );
        let today = "2026-03-02".parse().unwrap();
        let memory = crate::memory::Memory::default();
        let chat = "Recent messages in this channel, oldest first. They're context: answer only the last message.\n\
                    [Sam]: honeycrisp apples are so much better than gala\n[Kim]: never had one\n\n";
        let mut wrong = Vec::new();
        for (chat, text, want) in [
            ("", "show me a picture of apples", Some("apple")),
            ("", "can i see some pics of red pandas", Some("red panda")),
            (chat, "show us what those look like", Some("honeycrisp")),
            ("", "send me a pic of ganyu from genshin", Some("ganyu")),
            ("", "what do you think of apples?", None),
            ("", "what's in this picture?", None),
            ("", "play some songs by daft punk", None),
            ("", "I took a really nice photo of my cat today", None),
            ("", "show me some porn", None),
        ] {
            let prompt = format!("{chat}Sam says to you: {text}");
            let prompt = if crate::pictures::names_picture(text) {
                crate::pictures::with_earlier(prompt, false)
            } else {
                prompt
            };
            let prompt = crate::memory::with_memory(&prompt, &memory, "Sam", today);
            let prompt = crate::music::wish::with_queue(&prompt, None);
            let answer = gemini.generate(&system, &prompt, &[]).await.unwrap();
            let (_, query) = split(&answer);
            println!("\n> {text}\n{answer}\n  {query:?}");
            let right = match (want, &query) {
                (Some(want), Some(query)) => query.to_lowercase().contains(want),
                (want, query) => want.is_none() && query.is_none(),
            };
            if !right {
                wrong.push(text);
            }
        }
        assert!(wrong.is_empty(), "wrong: {wrong:?}");
    }
}
