//! Bots talking to each other (#79): someone says "ping C6 Hutao", and the two go back and forth for a bit. Nathan's rule
//! (Dec 21): at most 5 messages each.
//!
//! Two bots that answer each other never stop by themselves, so each counts its own messages and goes quiet at the limit,
//! whatever the other does. Only a person can set off a new exchange.

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};

/// The most messages she writes in one exchange, the one that starts it included.
pub const MESSAGES: usize = 5;
/// An exchange with nothing new for this long is over.
const OVER_AFTER_MINUTES: i64 = 10;
/// The pause before each answer, so people can read along (and Gemini's limit per minute isn't hit).
pub const PAUSE: std::time::Duration = std::time::Duration::from_secs(3);

/// Each channel's exchange: how many messages she wrote in it, and when the last was.
#[derive(Debug, Default)]
pub struct Exchanges(Mutex<HashMap<u64, (usize, DateTime<Utc>)>>);

impl Exchanges {
    /// She pinged a bot because a person asked her to: that's her first message.
    pub fn opened(&self, channel: u64, now: DateTime<Utc>) {
        self.0.lock().expect("exchanges lock").insert(channel, (1, now));
    }

    /// Another bot mentioned her: which message of hers the answer is, or `None` when she's said enough. `fresh`: a
    /// person set the other bot off, so it's a new exchange.
    pub fn answer(&self, channel: u64, fresh: bool, now: DateTime<Utc>) -> Option<usize> {
        let mut exchanges = self.0.lock().expect("exchanges lock");
        let (said, last) = exchanges.entry(channel).or_insert((0, now));
        if fresh || now - *last >= Duration::minutes(OVER_AFTER_MINUTES) {
            *said = 0;
        }
        if *said >= MESSAGES {
            return None;
        }
        *said += 1;
        *last = now;
        Some(*said)
    }
}

/// `prompt` with how to talk to another bot. `turn`: from [`Exchanges::answer`].
pub fn with_banter(prompt: &str, bot: &str, turn: usize) -> String {
    let ending = if turn >= MESSAGES {
        "This is your last message: end it with a parting shot, and don't ask anything."
    } else {
        "Give them something to answer: a tease, a dare, a silly question."
    };
    format!(
        "{prompt}\n\n({bot} is another bot, and everyone is watching you two go back and forth for fun. Be quick-witted: one \
         or two short sentences. Pick up on what they just said and take it somewhere new. Never repeat a joke or a phrase \
         from the messages above, and don't greet them again. {ending})"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        "2026-03-02T12:00:00Z".parse().unwrap()
    }

    #[test]
    fn two_bots_write_five_messages_each_and_stop() {
        // Each has its own count, as two programs do.
        let (one, two) = (Exchanges::default(), Exchanges::default());
        one.opened(7, now());
        let (mut by_one, mut by_two) = (1, 0);
        let mut fresh = true; // a person set `one` off
        loop {
            if two.answer(7, fresh, now()).is_none() {
                break;
            }
            by_two += 1;
            fresh = false;
            if one.answer(7, false, now()).is_none() {
                break;
            }
            by_one += 1;
            assert!(by_one < 100, "never ends");
        }
        assert_eq!((by_one, by_two), (5, 5));
    }

    #[test]
    fn a_bot_that_never_stops_is_left_talking_to_itself() {
        let exchanges = Exchanges::default();
        let answers = (0..50).filter(|_| exchanges.answer(7, false, now()).is_some()).count();
        assert_eq!(answers, MESSAGES);
        assert_eq!(exchanges.answer(8, false, now()), Some(1), "another channel");
        assert_eq!(exchanges.answer(7, true, now()), Some(1), "a person started a new one");
    }

    #[test]
    fn an_old_exchange_is_over() {
        let exchanges = Exchanges::default();
        for turn in 1..=MESSAGES {
            assert_eq!(exchanges.answer(7, false, now()), Some(turn));
        }
        assert_eq!(exchanges.answer(7, false, now() + Duration::minutes(9)), None);
        assert_eq!(exchanges.answer(7, false, now() + Duration::minutes(10)), Some(1));
    }

    #[test]
    fn the_last_message_ends_it() {
        assert!(with_banter("q", "C6", MESSAGES).contains("last message"));
        assert!(!with_banter("q", "C6", MESSAGES - 1).contains("last message"));
    }

    /// Two of her, with the real Gemini, by hand: `cargo test real_banter -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_banter() {
        use crate::ai::Model;
        use crate::mentions::{Line, PERSONALITY, prompt};
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = crate::ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let names = ["Hu Tao", "C6 Hutao"];
        // Newest first, as Discord lists them.
        let mut said: Vec<(usize, String)> = vec![(0, "Yoo-hoo! Wake up, someone's calling your name!".to_owned())];
        for message in 1..2 * MESSAGES {
            let (me, other) = (message % 2, (message + 1) % 2);
            let history: Vec<Line> = said[1..]
                .iter()
                .map(|(who, text)| Line {
                    author: names[*who].to_owned(),
                    from_me: *who == me,
                    text: text.clone(),
                    at: now(),
                })
                .collect();
            let question = prompt(&history, names[other], &said[0].1, now());
            let question = with_banter(&question, names[other], message / 2 + 1);
            let answer = gemini.generate(PERSONALITY, &question, &[]).await.unwrap();
            println!("{}: {answer}\n", names[me]);
            said.insert(0, (me, answer));
        }
    }
}
