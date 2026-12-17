//! `/roll`: a random number, 1 to 100 unless a different top is given (#5).
//!
//! The dice are passed in ([`Dice`]), so tests use a fixed sequence and never depend on chance. Every roll goes
//! through [`roll`], which is where per-friend luck hooks in: see [`LUCK`].

use poise::CreateReply;
use poise::serenity_prelude as serenity;

use crate::{Context, Error};

/// The default range's top.
pub const DEFAULT_MAX: u64 = 100;
/// The highest top `/roll` accepts.
pub const LARGEST_MAX: u64 = 1_000_000_000;
/// How far luck can go: at most "best (or worst) of 1 + this many" rolls.
pub const MAX_LUCK: u32 = 5;

/// Per-friend luck, by Discord user ID. Positive: that many extra rolls, keeping the highest. Negative: extra
/// rolls keeping the lowest. Nathan's call (Dec 16): this table lives in the public repo on purpose; friends
/// finding it is part of the joke. Get an ID with Discord's Developer Mode (right-click a user > Copy User ID).
pub const LUCK: &[(u64, i32)] = &[];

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

/// A user's luck from `table`, capped at [`MAX_LUCK`] either way.
pub fn luck(table: &[(u64, i32)], user: u64) -> i32 {
    let cap = MAX_LUCK as i32;
    table
        .iter()
        .find(|(id, _)| *id == user)
        .map_or(0, |(_, luck)| (*luck).clamp(-cap, cap))
}

/// One roll from 1 to `max` with `luck` applied: the best (lucky) or worst (unlucky) of `1 + |luck|` rolls.
pub fn roll(dice: &mut impl Dice, max: u64, luck: i32) -> u64 {
    let first = dice.roll(max);
    (0..luck.unsigned_abs()).fold(first, |kept, _| {
        let next = dice.roll(max);
        if luck > 0 { kept.max(next) } else { kept.min(next) }
    })
}

/// The reply, e.g. "🎲 <@123> rolled **57** (1–100)".
pub fn reply(user: u64, result: u64, max: u64) -> String {
    format!("🎲 <@{user}> rolled **{result}** (1–{max})")
}

/// Roll a random number, 1 to 100 unless you pick the top
#[poise::command(slash_command, rename = "roll")]
pub async fn roll_command(
    ctx: Context<'_>,
    #[description = "The highest number (default 100)"]
    #[min = 2]
    #[max = 1_000_000_000]
    max: Option<u64>,
) -> Result<(), Error> {
    let max = max.unwrap_or(DEFAULT_MAX).clamp(2, LARGEST_MAX);
    let user = ctx.author().id.get();
    // The generator isn't kept across an await: roll first, then send.
    let result = roll(&mut rand::thread_rng(), max, luck(LUCK, user));
    // The roller's name shows as a mention, but nobody is pinged.
    let message = CreateReply::default()
        .content(reply(user, result, max))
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
    fn a_normal_roll_is_one_roll() {
        let mut dice = Fixed::new(&[57]);
        assert_eq!(roll(&mut dice, 100, 0), 57);
        assert_eq!(dice.asked, vec![100]);
    }

    #[test]
    fn lucky_keeps_the_best_and_unlucky_the_worst() {
        assert_eq!(roll(&mut Fixed::new(&[10, 90, 40]), 100, 2), 90);
        assert_eq!(roll(&mut Fixed::new(&[10, 90, 40]), 100, -2), 10);
        assert_eq!(roll(&mut Fixed::new(&[50, 3]), 100, -1), 3);
    }

    #[test]
    fn luck_comes_from_the_table_and_is_capped() {
        let table = [(1, 2), (2, -3), (3, 99), (4, -99)];
        assert_eq!(luck(&table, 1), 2);
        assert_eq!(luck(&table, 2), -3);
        assert_eq!(luck(&table, 3), MAX_LUCK as i32);
        assert_eq!(luck(&table, 4), -(MAX_LUCK as i32));
        assert_eq!(luck(&table, 5), 0, "everyone else rolls fair");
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
    fn the_reply_names_the_roller_and_the_range() {
        assert_eq!(reply(123, 57, 100), "🎲 <@123> rolled **57** (1–100)");
    }

    #[test]
    fn the_luck_table_has_no_duplicate_users() {
        for (i, (id, _)) in LUCK.iter().enumerate() {
            assert!(
                LUCK[i + 1..].iter().all(|(other, _)| other != id),
                "user {id} is listed twice"
            );
        }
    }
}
