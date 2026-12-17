//! `/roll`: a random number, 1 to 100 unless a different top is given (#5, #45).
//!
//! Doubles (numbers whose digits are all the same, like 11, 22 or 333) get a "BOOM!!" reply. The people listed in
//! `src/skew.md` roll doubles [`SKEW`] times as often as everyone else.
//!
//! The dice are passed in ([`Dice`]), so tests use fixed rolls and never depend on chance.

use std::sync::LazyLock;

use poise::CreateReply;
use poise::serenity_prelude as serenity;

use crate::{Context, Error};

/// The default range's top.
pub const DEFAULT_MAX: u64 = 100;
/// The highest top `/roll` accepts.
pub const LARGEST_MAX: u64 = 1_000_000_000;
/// How many times as often the people in `src/skew.md` roll doubles.
pub const SKEW: u64 = 3;

/// The list of skewed users. Matt's call (Dec 16): it lives in the public repo; friends finding it is part of the
/// joke.
pub const SKEW_FILE: &str = include_str!("../skew.md");

/// The user IDs in [`SKEW_FILE`]. A test checks that the file parses, so this never fails in the bot.
static SKEWED: LazyLock<Vec<u64>> = LazyLock::new(|| skewed_users(SKEW_FILE).expect("src/skew.md"));

/// The user IDs listed in `text`: every line that starts with "- " holds one, followed by an optional note. A
/// line like that without an ID is an error, so a typo can't quietly leave someone out.
pub fn skewed_users(text: &str) -> Result<Vec<u64>, String> {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("- "))
        .map(|entry| {
            let id = entry.split_whitespace().next().unwrap_or("");
            id.parse::<u64>().map_err(|_| format!("not a user ID: {entry:?}"))
        })
        .collect()
}

/// Something that rolls a number from `1` to `max`, both included.
pub trait Dice {
    fn roll(&mut self, max: u64) -> u64;
}

/// The real dice.
impl<R: rand::Rng> Dice for R {
    fn roll(&mut self, max: u64) -> u64 {
        self.gen_range(1..=max)
    }
}

/// Whether `n` is a double: two or more digits, all the same.
pub fn is_double(n: u64) -> bool {
    let digits = n.to_string();
    digits.len() >= 2 && digits.bytes().all(|d| d == digits.as_bytes()[0])
}

/// Every double from 1 to `max`, smallest first.
pub fn doubles(max: u64) -> Vec<u64> {
    let mut found = Vec::new();
    // 11, 111, 1111…: each double is one of these times a digit.
    let mut ones: u64 = 11;
    while ones <= max {
        found.extend((1..=9).map(|d| ones * d).filter(|&n| n <= max));
        ones = ones * 10 + 1;
    }
    found
}

/// One roll from 1 to `max`. Fair unless `skewed`; then a double comes up [`SKEW`] times as often (every number is
/// a double if that would pass certainty), and each double, and each other number, stays equally likely.
pub fn roll(dice: &mut impl Dice, max: u64, skewed: bool) -> u64 {
    let doubles = doubles(max);
    let count = doubles.len() as u64;
    if !skewed || count == 0 {
        return dice.roll(max);
    }
    // The first SKEW × count of the `max` slots are doubles (each double gets SKEW slots); the rest is a fair
    // roll among the numbers that aren't.
    let slot = dice.roll(max);
    if slot <= SKEW * count {
        return doubles[((slot - 1) % count) as usize];
    }
    nth_non_double(&doubles, dice.roll(max - count))
}

/// The `n`th number (from 1) that isn't in `doubles`, which is sorted.
fn nth_non_double(doubles: &[u64], n: u64) -> u64 {
    doubles.iter().fold(n, |x, &d| if d <= x { x + 1 } else { x })
}

/// The reply, e.g. "<@123> you rolled 57!", or "<@123> BOOM!! You rolled 77" for a double.
pub fn reply(user: u64, result: u64) -> String {
    if is_double(result) {
        format!("<@{user}> BOOM!! You rolled {result}")
    } else {
        format!("<@{user}> you rolled {result}!")
    }
}

/// Roll a random number, 1 to 100 unless you pick the top
#[poise::command(slash_command, rename = "roll")]
pub async fn roll_command(
    ctx: Context<'_>,
    #[description = "The highest number (default 100)"]
    #[min = 2]
    #[max = 1_000_000_000]
    n: Option<u64>,
) -> Result<(), Error> {
    let max = n.unwrap_or(DEFAULT_MAX).clamp(2, LARGEST_MAX);
    let user = ctx.author().id.get();
    // The generator isn't kept across an await: roll first, then send.
    let result = roll(&mut rand::thread_rng(), max, SKEWED.contains(&user));
    // The roller's name shows as a mention, but nobody is pinged.
    let message = CreateReply::default()
        .content(reply(user, result))
        .allowed_mentions(serenity::CreateAllowedMentions::new());
    ctx.send(message).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dice that return a fixed sequence, and record the tops they were asked for.
    struct Fixed {
        values: Vec<u64>,
        asked: Vec<u64>,
    }

    impl Fixed {
        fn new(values: &[u64]) -> Self {
            Self {
                values: values.iter().rev().copied().collect(),
                asked: Vec::new(),
            }
        }
    }

    impl Dice for Fixed {
        fn roll(&mut self, max: u64) -> u64 {
            self.asked.push(max);
            self.values.pop().expect("rolled more times than expected")
        }
    }

    #[test]
    fn a_fair_roll_is_one_roll() {
        let mut dice = Fixed::new(&[57]);
        assert_eq!(roll(&mut dice, 100, false), 57);
        assert_eq!(dice.asked, vec![100]);
        let mut dice = Fixed::new(&[3]);
        assert_eq!(
            roll(&mut dice, 10, true),
            3,
            "no doubles up to 10, so skew changes nothing"
        );
        assert_eq!(dice.asked, vec![10]);
    }

    #[test]
    fn doubles_are_two_or_more_of_the_same_digit() {
        for n in [11, 22, 99, 111, 555, 7777, 999_999_999] {
            assert!(is_double(n), "{n}");
        }
        for n in [1, 9, 10, 12, 100, 101, 1000, 1211] {
            assert!(!is_double(n), "{n}");
        }
    }

    #[test]
    fn doubles_lists_every_double_in_order() {
        assert_eq!(doubles(10), Vec::<u64>::new());
        assert_eq!(doubles(33), vec![11, 22, 33]);
        assert_eq!(doubles(100), vec![11, 22, 33, 44, 55, 66, 77, 88, 99]);
        let every: Vec<u64> = (1..=100_000).filter(|&n| is_double(n)).collect();
        assert_eq!(doubles(100_000), every);
        let all = doubles(LARGEST_MAX);
        assert_eq!(all.len(), 8 * 9, "two to nine digits, nine of each");
        assert!(all.windows(2).all(|w| w[0] < w[1]));
        assert!(all.iter().all(|&n| is_double(n)));
    }

    /// How many first rolls (each equally likely) give a double, for a skewed roll from 1 to `max`.
    fn double_slots(max: u64) -> usize {
        (1..=max)
            .filter(|&slot| is_double(roll(&mut Fixed::new(&[slot, 1]), max, true)))
            .count()
    }

    #[test]
    fn skewed_users_roll_doubles_three_times_as_often() {
        // Fair: 9 doubles in 100. Skewed: 27 of the 100 equally likely first rolls give a double.
        assert_eq!(double_slots(100), 27);
        assert_eq!(double_slots(1000), 3 * 18);
        assert_eq!(double_slots(30), 3 * 2);
    }

    #[test]
    fn each_double_stays_equally_likely() {
        let mut counts = std::collections::HashMap::new();
        for slot in 1..=27 {
            *counts.entry(roll(&mut Fixed::new(&[slot]), 100, true)).or_insert(0) += 1;
        }
        assert_eq!(counts.len(), 9);
        assert!(counts.values().all(|&c| c == 3), "{counts:?}");
    }

    #[test]
    fn otherwise_a_skewed_roll_is_fair_among_the_rest() {
        // A first roll past the double slots rolls again among the 91 numbers from 1 to 100 that aren't doubles.
        let mut dice = Fixed::new(&[28, 11]);
        assert_eq!(roll(&mut dice, 100, true), 12);
        assert_eq!(dice.asked, vec![100, 91]);
        let rest: Vec<u64> = (1..=91).map(|n| roll(&mut Fixed::new(&[100, n]), 100, true)).collect();
        let expected: Vec<u64> = (1..=100).filter(|&n| !is_double(n)).collect();
        assert_eq!(rest, expected, "each one exactly once");
    }

    #[test]
    fn the_real_dice_reach_both_ends_and_never_leave_the_range() {
        // Not a test of chance: 1 to 3 has few enough values that 2,000 rolls hit each one.
        let mut rng = rand::thread_rng();
        let mut seen = [false; 4];
        for _ in 0..2000 {
            let n = Dice::roll(&mut rng, 3);
            assert!((1..=3).contains(&n));
            seen[n as usize] = true;
        }
        assert!(seen[1] && seen[2] && seen[3]);
    }

    #[test]
    fn the_reply_says_what_was_rolled_and_booms_on_doubles() {
        assert_eq!(reply(123, 57), "<@123> you rolled 57!");
        assert_eq!(reply(123, 77), "<@123> BOOM!! You rolled 77");
        assert_eq!(reply(123, 100), "<@123> you rolled 100!");
        assert_eq!(reply(123, 11), "<@123> BOOM!! You rolled 11");
        assert_eq!(reply(123, 999), "<@123> BOOM!! You rolled 999");
    }

    #[test]
    fn skew_lists_one_id_per_dash_line_and_rejects_typos() {
        assert_eq!(
            skewed_users("# Skewed\n\nSome prose, e.g. `- 1 Example`.\n- 123456789012345678 Matt\n  - 42\n"),
            Ok(vec![123_456_789_012_345_678, 42])
        );
        assert!(
            skewed_users("- 42\n- matt\n").is_err(),
            "a dash line without an ID is an error"
        );
        assert_eq!(skewed_users("no list here"), Ok(vec![]));
    }

    #[test]
    fn the_real_skew_file_parses_and_has_no_duplicates() {
        let ids = skewed_users(SKEW_FILE).expect("src/skew.md");
        for (i, id) in ids.iter().enumerate() {
            assert!(!ids[i + 1..].contains(id), "user {id} is listed twice");
        }
    }
}
