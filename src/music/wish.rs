//! Asking for music in plain words: "@bot play some songs by Polyphia". The AI that answers mentions also names the
//! songs, on lines of their own that nobody sees, in the same answer: no second request from the daily quota, and
//! nothing that only one AI provider offers.

/// The most songs one message adds.
pub const MAX_WISHES: usize = 10;
/// What a line naming a song starts with.
const MARK: &str = "PLAY:";
/// A song's name longer than this isn't one.
const MAX_CHARS: usize = 300;

/// Added to the AI's instructions.
pub const INSTRUCTIONS: &str = "

MUSIC:

- You can put songs in this server's music queue. Do it only when the last message asks you to play, add or queue music.
  Talking about music, asking what you like or asking for recommendations isn't asking you to play it.
- To do it, write your short reply as usual, then one line for each song, exactly like this:
PLAY: Artist - Song title
- They asked for one song: one line. They asked for some songs by an artist, or from a game, show or album: 5 lines, or
  the number they said, never more than 10. Choose real, well-known songs that you're sure exist, each one different.
- For a show or game, use songs from its soundtrack, with the artist who performs them.
- If a short name could mean several songs, go by the recent messages and what's in the queue.
- If they gave a YouTube or Spotify link, put the link itself after PLAY: instead.
- Those lines are hidden from everyone, and a note under your reply says what was really added. So don't list the songs
  in your reply, and don't say they're already playing.";

/// Splits the AI's answer into what people see and the songs it names.
pub fn split(answer: &str) -> (String, Vec<String>) {
    let mut wishes: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for line in answer.lines() {
        // Models like to dress lines up: bullets, bold, code.
        let bare = line
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '-' | '•' | '>'))
            .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`'));
        let Some(wish) = bare.get(..MARK.len()).filter(|m| m.eq_ignore_ascii_case(MARK)) else {
            seen.push(line);
            continue;
        };
        let wish = bare[wish.len()..].trim_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '"'));
        let repeated = wishes.iter().any(|w| w.eq_ignore_ascii_case(wish));
        if !wish.is_empty() && wish.chars().count() <= MAX_CHARS && !repeated && wishes.len() < MAX_WISHES {
            wishes.push(wish.to_owned());
        }
    }
    // Left over when the lines were in a code block.
    seen.retain(|line| line.trim() != "```");
    (seen.join("\n").trim().to_owned(), wishes)
}

/// The question with what's playing, so "more like this" and short names make sense. `queue`: what `/queue` says.
pub fn with_queue(prompt: String, queue: Option<&str>) -> String {
    match queue {
        Some(queue) => format!("{prompt}\n\nThe music queue right now:\n{queue}"),
        None => prompt,
    }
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

/// The note: the songs added (their labels), and how many couldn't be found.
pub fn note(added: &[String], missing: usize) -> String {
    let mut lines = Vec::new();
    if !added.is_empty() {
        lines.push(format!("Added {}", added.join(", ")));
    }
    if missing > 0 {
        let songs = if missing == 1 { "song" } else { "songs" };
        lines.push(format!("Couldn't find {missing} {songs}."));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_ordinary_answer_is_left_alone() {
        let answer = "Hehe~ I love that band!\n\nEspecially the play: it was great.";
        assert_eq!(split(answer), (answer.to_owned(), vec![]));
    }

    #[test]
    fn songs_are_taken_out_of_the_answer() {
        let (text, wishes) = split("A fine choice, client!\nPLAY: Polyphia - G.O.A.T.\nPLAY: Polyphia - Playing God");
        assert_eq!(text, "A fine choice, client!");
        assert_eq!(wishes, ["Polyphia - G.O.A.T.", "Polyphia - Playing God"]);
    }

    #[test]
    fn dressed_up_lines_count_too() {
        let (text, wishes) = split("Sure!\n```\n- **PLAY: A - B**\nplay: `C - D`\n```\nPLAY:\nPLAY: a - b");
        assert_eq!(text, "Sure!");
        assert_eq!(wishes, ["A - B", "C - D"], "no empty ones and no repeats");
    }

    #[test]
    fn links_survive() {
        let (_, wishes) = split("PLAY: https://youtu.be/dQw4w9WgXcQ?si=a_b-");
        assert_eq!(wishes, ["https://youtu.be/dQw4w9WgXcQ?si=a_b-"]);
    }

    #[test]
    fn one_message_adds_only_so_many() {
        let many: String = (0..30).map(|i| format!("PLAY: Song {i}\n")).collect();
        assert_eq!(split(&many).1.len(), MAX_WISHES);
        assert!(split(&format!("PLAY: {}", "x".repeat(MAX_CHARS + 1))).1.is_empty());
    }

    #[test]
    fn letters_of_any_length_dont_break_it() {
        assert_eq!(split("失礼しますが、RIP♡").0, "失礼しますが、RIP♡");
    }

    #[test]
    fn the_note_says_what_really_happened() {
        assert_eq!(note(&["**a**".into(), "**b**".into()], 0), "Added **a**, **b**");
        assert_eq!(note(&["**a**".into()], 1), "Added **a**\nCouldn't find 1 song.");
        assert_eq!(note(&[], 2), "Couldn't find 2 songs.");
        assert_eq!(with_note("Hi", "x\ny"), "Hi\n-# x\n-# y");
        assert_eq!(with_note("", "x"), "-# x");
    }

    #[test]
    fn the_ai_sees_the_queue_when_there_is_one() {
        assert_eq!(with_queue("q".into(), None), "q");
        assert!(with_queue("q".into(), Some("Now: **a**")).ends_with("Now: **a**"));
    }
}
