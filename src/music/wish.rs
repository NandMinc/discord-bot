//! Asking for music in plain words: "@bot play some songs by Polyphia". The AI that answers mentions also names the
//! songs, on lines of their own that nobody sees, in the same answer: no second request from the daily quota, and
//! nothing that only one AI provider offers.

/// The most songs one message adds.
pub const MAX_WISHES: usize = 10;
/// What a line naming a song starts with.
const MARK: &str = "PLAY:";
/// What a line changing the queue starts with.
const QUEUE_MARK: &str = "QUEUE:";
/// A song's name longer than this isn't one.
const MAX_CHARS: usize = 300;

/// Added to the AI's instructions. Small models follow whole examples better than rules: check a change with
/// `real_requests_are_understood` below.
pub const INSTRUCTIONS: &str = "

MUSIC:

You run this server's music queue. When the last message tells you to play, add or queue music, write your short reply,
then one line for each song, starting with PLAY: and nothing else on it. Without those lines, nothing is played.

Someone says: add bohemian rhapsody
You write:
<your reply, one short sentence>
PLAY: bohemian rhapsody

Someone says: play two songs from daft punk
You write:
<your reply, one short sentence>
PLAY: Daft Punk - One More Time
PLAY: Daft Punk - Get Lucky

Someone says: replace the queue with just thunderstruck
You write:
<your reply, one short sentence>
QUEUE: REPLACE
PLAY: thunderstruck

Someone says: play only numb
You write:
<your reply, one short sentence>
QUEUE: REPLACE
PLAY: numb

Someone says: empty the queue
You write:
<your reply, one short sentence>
QUEUE: CLEAR

Someone says: pause the music
You write:
<your reply, one short sentence: that you leave that to them, and the one command that does exactly what they asked>

Someone says: any songs you'd recommend for the gym?
You write:
<your reply: some ideas, and that they can ask you to play them>

- A song they name: its title in their own words, without 'only', 'just' or 'now' when that's how they ask and not part
  of the title. Add the artist only if they said it or the recent messages make it certain. Never guess the artist.
- Some songs by an artist, or from a game, show or album: 5 lines, or the number they said, at most 10. Different, real,
  well-known songs, each as PLAY: Artist - Title.
- A YouTube or Spotify link: PLAY: and the link.
- QUEUE: REPLACE only when they want the new songs INSTEAD of the queue. Adding songs never needs a QUEUE: line.
- Opinions and recommendations are just talk: no PLAY: lines.
- You can't skip, pause, resume or stop the music, or show the queue. Asked for that, tell them the command with that
  very name (skip: /skip, stop: /stop, pause: /pause, resume: /resume, show the queue: /queue, play along
  with someone's Spotify: /listen), and never say or hint that you did it.
- People don't see those lines. A note under your reply says what was really done, so don't list the songs yourself.";

/// Put after the question, where a model pays the most attention.
const REMINDER: &str = "(If that asks you to play, add or queue music, or to replace or clear the queue, end your \
     answer with the PLAY: or QUEUE: lines. If it doesn't, write none.)";

/// What to do with the songs that are already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Queue {
    #[default]
    Keep,
    /// Stop them all and play the new ones.
    Replace,
    /// Take away the waiting ones.
    Clear,
}

/// What an answer asks of the music.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Wish {
    pub songs: Vec<String>,
    pub queue: Queue,
}

impl Wish {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Whether someone's own words ask to take songs away. The AI alone can't decide that: it has wiped a queue for "play
/// some songs".
fn takes_away(question: &str) -> bool {
    const WORDS: [&str; 18] = [
        "replace", "clear", "empty", "wipe", "reset", "remove", "delete", "instead", "only", "just", "nothing", "swap",
        "scrap", "ditch", "dump", "flush", "drop", "rid",
    ];
    let question = question.to_lowercase();
    question.split(|c: char| !c.is_alphanumeric()).any(|word| {
        WORDS.iter().any(|w| {
            word.strip_prefix(w)
                .is_some_and(|rest| matches!(rest, "" | "d" | "s" | "ed" | "ing"))
        })
    })
}

/// What follows `mark` on a line, if it starts with it.
fn after<'a>(line: &'a str, mark: &str) -> Option<&'a str> {
    line.get(..mark.len()).filter(|m| m.eq_ignore_ascii_case(mark))?;
    Some(line[mark.len()..].trim_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '"')))
}

fn words(text: &str) -> Vec<String> {
    let words = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    words.map(str::to_lowercase).collect()
}

/// Takes the artist off a song when the AI made it up: the title is theirs (`question`), but nobody mentioned the artist
/// (`known`: the whole prompt). It picked Paramore's "Playing God" for someone who meant Polyphia's; the search does
/// better with the title alone.
fn without_guess(song: &str, question: &str, known: &str) -> String {
    let Some((artist, title)) = song.split_once(" - ") else {
        return song.to_owned();
    };
    let (asked, known) = (words(question), words(known));
    let title_is_theirs = words(title).iter().all(|w| asked.contains(w));
    let artist_is_known = words(artist).iter().all(|w| known.contains(w));
    if title_is_theirs && !artist_is_known {
        title
    } else {
        song
    }
    .to_owned()
}

/// Splits the AI's answer to `question` into what people see and what it asks of the music. `known` is
/// everything the AI was told.
pub fn split(question: &str, known: &str, answer: &str) -> (String, Wish) {
    let mut wish = Wish::default();
    let mut seen: Vec<&str> = Vec::new();
    let alone = answer.to_ascii_uppercase().matches(MARK).count() == 1;
    for line in answer.lines() {
        // Models like to dress lines up: bullets, bold, code.
        let bare = line
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '-' | '•' | '>'))
            .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`'));
        if let Some(song) = after(bare, MARK) {
            // Several songs are its own choice, artists and all.
            let song = if alone {
                without_guess(song, question, known)
            } else {
                song.to_owned()
            };
            let repeated = wish.songs.iter().any(|s| s.eq_ignore_ascii_case(&song));
            let fits = wish.songs.len() < MAX_WISHES && song.chars().count() <= MAX_CHARS;
            if !song.is_empty() && fits && !repeated {
                wish.songs.push(song);
            }
        } else if let Some(what) = after(bare, QUEUE_MARK) {
            match what.to_ascii_uppercase().as_str() {
                "REPLACE" => wish.queue = Queue::Replace,
                "CLEAR" => wish.queue = Queue::Clear,
                _ => {}
            }
        } else {
            seen.push(line);
        }
    }
    // Clear, then new songs: that's replacing. Replacing with nothing isn't anything they asked for.
    wish.queue = match (wish.queue, wish.songs.is_empty()) {
        _ if !takes_away(question) => Queue::Keep,
        (Queue::Clear, false) => Queue::Replace,
        (Queue::Replace, true) => Queue::Keep,
        (queue, _) => queue,
    };
    // Left over when the lines were in a code block.
    seen.retain(|line| line.trim() != "```");
    (seen.join("\n").trim().to_owned(), wish)
}

/// The question with what's playing, so "more like this" and short names make sense. `queue`: what `/queue` says.
pub fn with_queue(prompt: &str, queue: Option<&str>) -> String {
    let queue = queue.map(|queue| format!("The music queue right now:\n{queue}\n\n"));
    format!("{}{prompt}\n\n{REMINDER}", queue.unwrap_or_default())
}

/// The reply with the note about what was added, in Discord's small print.
pub fn with_note(reply: &str, note: &str) -> String {
    let note: Vec<String> = note.lines().map(|line| format!("-# {line}")).collect();
    let note = note.join("\n");
    if reply.is_empty() {
        note
    } else {
        format!("{reply}\n{note}")
    }
}

/// The note: how many songs were taken away, the songs added (their labels), and how many couldn't be found.
pub fn note(queue: Queue, removed: usize, added: &[String], missing: usize) -> String {
    let songs = |n: usize| format!("{n} song{}", if n == 1 { "" } else { "s" });
    let mut lines = Vec::new();
    match queue {
        Queue::Keep => {}
        Queue::Replace if added.is_empty() => lines.push("The queue is as it was.".to_owned()),
        Queue::Replace if removed > 0 => lines.push(format!("Took out {}", songs(removed))),
        Queue::Replace => {}
        Queue::Clear if removed > 0 => lines.push(format!("Took {} out of the queue", songs(removed))),
        Queue::Clear => lines.push("No songs were waiting.".to_owned()),
    }
    if !added.is_empty() {
        lines.push(format!("Added {}", added.join(", ")));
    }
    if missing > 0 {
        lines.push(format!("Couldn't find {}.", songs(missing)));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_answer_is_left_alone() {
        let answer = "Hehe~ I love that band!\n\nEspecially the play: it was great.";
        assert_eq!(split("", "", answer), (answer.to_owned(), Wish::default()));
    }

    #[test]
    fn songs_are_taken_out_of_the_answer() {
        let (text, wish) = split(
            "",
            "",
            "A fine choice, client!\nPLAY: Polyphia - G.O.A.T.\nPLAY: Polyphia - Playing God",
        );
        assert_eq!(text, "A fine choice, client!");
        assert_eq!(wish.songs, ["Polyphia - G.O.A.T.", "Polyphia - Playing God"]);
        assert_eq!(wish.queue, Queue::Keep);
    }

    #[test]
    fn dressed_up_lines_count_too() {
        let (text, wish) = split(
            "",
            "",
            "Sure!\n```\n- **PLAY: A - B**\nplay: `C - D`\n```\nPLAY:\nPLAY: a - b",
        );
        assert_eq!(text, "Sure!");
        assert_eq!(wish.songs, ["A - B", "C - D"], "no empty ones and no repeats");
    }

    #[test]
    fn links_survive() {
        let (_, wish) = split("", "", "PLAY: https://youtu.be/dQw4w9WgXcQ?si=a_b-");
        assert_eq!(wish.songs, ["https://youtu.be/dQw4w9WgXcQ?si=a_b-"]);
    }

    #[test]
    fn one_message_adds_only_so_many() {
        let many: String = (0..30).map(|i| format!("PLAY: Song {i}\n")).collect();
        assert_eq!(split("", "", &many).1.songs.len(), MAX_WISHES);
        assert!(
            split("", "", &format!("PLAY: {}", "x".repeat(MAX_CHARS + 1)))
                .1
                .is_empty()
        );
    }

    #[test]
    fn letters_of_any_length_dont_break_it() {
        assert_eq!(split("", "", "失礼しますが、RIP♡").0, "失礼しますが、RIP♡");
    }

    #[test]
    fn the_queue_changes_only_when_told() {
        let queue = |text: &str| split("clear it", "", text).1.queue;
        assert_eq!(queue("Sure!\nQUEUE: REPLACE\nPLAY: A - B"), Queue::Replace);
        assert_eq!(queue("Sure!\n**QUEUE: CLEAR**"), Queue::Clear);
        assert_eq!(queue("QUEUE: CLEAR\nPLAY: A - B"), Queue::Replace);
        assert_eq!(queue("QUEUE: REPLACE"), Queue::Keep, "with what?");
        assert_eq!(queue("QUEUE: BURN\nPLAY: A - B"), Queue::Keep);
        assert_eq!(split("clear it", "", "Done!\nQUEUE: CLEAR").0, "Done!");
        assert!(!split("clear it", "", "QUEUE: CLEAR").1.is_empty() && split("", "", "Hi").1.is_empty());
    }

    #[test]
    fn the_note_says_what_really_happened() {
        let (a, b) = ("**a**".to_owned(), "**b**".to_owned());
        assert_eq!(note(Queue::Keep, 0, &[a.clone(), b], 0), "Added **a**, **b**");
        assert_eq!(
            note(Queue::Keep, 0, std::slice::from_ref(&a), 1),
            "Added **a**\nCouldn't find 1 song."
        );
        assert_eq!(
            note(Queue::Replace, 12, std::slice::from_ref(&a), 0),
            "Took out 12 songs\nAdded **a**"
        );
        assert_eq!(note(Queue::Replace, 0, &[a], 0), "Added **a**");
        assert_eq!(
            note(Queue::Replace, 0, &[], 2),
            "The queue is as it was.\nCouldn't find 2 songs."
        );
        assert_eq!(note(Queue::Clear, 1, &[], 0), "Took 1 song out of the queue");
        assert_eq!(note(Queue::Clear, 0, &[], 0), "No songs were waiting.");
        assert_eq!(with_note("Hi", "x\ny"), "Hi\n-# x\n-# y");
        assert_eq!(with_note("", "x"), "-# x");
    }

    /// The real Gemini, with the key in `.env`, by hand only: `cargo test real_requests -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_requests_are_understood() {
        use crate::ai::{AiError, Model};
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = crate::ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let system = crate::mentions::server_instructions();
        let waiting =
            "Now: **Calliope Mori - Red** (3:43)\n1. **Sakura no Uta OST** (1:46)\n2. **RWBY - Red Like Roses** (2:10)";
        let ask = async |text: &str| {
            let prompt = with_queue(&format!("Nathan says to you: {text}"), Some(waiting));
            // The free tier allows only so many a minute.
            let mut answer = gemini.generate(&system, &prompt, &[]).await;
            while matches!(answer, Err(AiError::Busy | AiError::Overloaded | AiError::RateLimited)) {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                answer = gemini.generate(&system, &prompt, &[]).await;
            }
            let answer = answer.unwrap();
            let (seen, wish) = split(text, &prompt, &answer);
            println!("\n> {text}\n{seen}\n  {wish:?}");
            wish
        };
        let one = |wish: &Wish, name: &str| wish.songs.len() == 1 && wish.songs[0].to_lowercase().contains(name);
        let adds = |wish: &Wish| wish.queue == Queue::Keep;
        let replaces = |wish: &Wish| wish.queue == Queue::Replace;
        type Good<'a> = Box<dyn Fn(&Wish) -> bool + 'a>;
        let cases: Vec<(&str, Good<'_>)> = vec![
            (
                "replace the queue with only playing god",
                Box::new(|w| replaces(w) && one(w, "playing god")),
            ),
            (
                "clear the q and play playing god by polyphia",
                Box::new(|w| replaces(w) && one(w, "playing god")),
            ),
            ("play only halo", Box::new(|w| replaces(w) && one(w, "halo"))),
            ("add RIP to the q", Box::new(|w| adds(w) && one(w, "rip"))),
            (
                "add just the way you are to the queue",
                Box::new(|w| adds(w) && one(w, "just the way you are")),
            ),
            (
                "play some songs from polyphia",
                Box::new(|w| adds(w) && (3..=10).contains(&w.songs.len())),
            ),
            (
                "add some songs from solo leveling",
                Box::new(|w| adds(w) && (3..=10).contains(&w.songs.len())),
            ),
            ("clear the queue", Box::new(|w| w.queue == Queue::Clear)),
            ("what do you think of polyphia?", Box::new(Wish::is_empty)),
            ("got any song recommendations for studying?", Box::new(Wish::is_empty)),
            ("skip this song", Box::new(Wish::is_empty)),
        ];
        let mut wrong = Vec::new();
        for (text, good) in &cases {
            for _ in 0..2 {
                if !good(&ask(text).await) {
                    wrong.push(*text);
                }
            }
        }
        assert!(wrong.is_empty(), "misunderstood: {wrong:?}");
    }

    #[test]
    fn the_ai_sees_the_queue_and_then_the_question() {
        assert!(with_queue("q", None).starts_with("q\n"));
        let both = with_queue("q", Some("Now: **a**"));
        assert!(both.find("Now: **a**") < both.find("\nq\n") && both.ends_with(REMINDER));
    }

    #[test]
    fn an_artist_the_ai_made_up_is_left_out() {
        let song = |question: &str, known: &str, song: &str| without_guess(song, question, known);
        let asked = "replace the queue with only playing god";
        assert_eq!(song(asked, asked, "Paramore - Playing God"), "Playing God");
        let chat = "[Matt]: polyphia is great\nreplace the queue with only playing god";
        assert_eq!(song(asked, chat, "Polyphia - Playing God"), "Polyphia - Playing God");
        let asked = "play some songs from daft punk";
        assert_eq!(song(asked, asked, "Daft Punk - Get Lucky"), "Daft Punk - Get Lucky");
        let asked = "songs from solo leveling";
        assert_eq!(
            song(asked, asked, "LiSA - ReawakeR"),
            "LiSA - ReawakeR",
            "its own choice of song"
        );
        assert_eq!(song(asked, asked, "numb"), "numb");
    }

    #[test]
    fn the_ai_cant_wipe_the_queue_by_itself() {
        let answer = "Sure!\nQUEUE: REPLACE\nPLAY: A - B";
        for question in [
            "play some songs from polyphia",
            "add RIP to the q",
            "play overture",
            "add clearly",
        ] {
            let wish = split(question, "", answer).1;
            assert_eq!((wish.queue, wish.songs.len()), (Queue::Keep, 1), "{question}");
        }
        for question in [
            "Replace the queue with a",
            "play ONLY a",
            "play a instead",
            "I want the queue cleared, then a",
        ] {
            assert_eq!(split(question, "", answer).1.queue, Queue::Replace, "{question}");
        }
    }
}
