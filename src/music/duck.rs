//! Ducking (#51): the music goes quieter while someone talks and comes back after. Only the volume over time is here;
//! `player` tells it every 20 ms whose sound arrived. It can't tell loud from soft, since it never decrypts anything, so
//! it goes by how long sound lasts.
//!
//! The numbers are in `duck.txt`, built into the bot; a test bot follows the file as it's saved (`eq::follow`).

use std::collections::HashMap;
use std::sync::{LazyLock, PoisonError, RwLock};

/// The settings the bot ships with.
const SHIPPED: &str = include_str!("duck.txt");
/// The length of a step, in ms.
const STEP: f32 = 20.0;
/// Steps without sound that don't break it off: packets don't arrive exactly every 20 ms.
const GAP: u32 = 5;
/// Steps of silence after which an open microphone gets another chance (2 s).
const FORGIVEN: u32 = 100;
/// Steps of silence after which someone is forgotten (a minute).
const GONE: u32 = 3000;

/// How it behaves. Times are in steps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// The music's volume while someone talks (1 is full).
    quiet: f32,
    /// How long sound must go on before it counts as talking. Shorter is a click, a cough or a flickering microphone.
    start: u32,
    /// How long going down and coming back take.
    down: u32,
    up: u32,
    /// How long it stays down after the last sound, so it doesn't pump between sentences.
    hold: u32,
    /// Sound that goes on this long without a pause is a microphone left open, not talking.
    open_mic: u32,
}

/// Reads the settings: each on its own line, all of them needed. `Err` names the line.
pub fn parse(text: &str) -> Result<Settings, String> {
    let mut found: HashMap<String, f32> = HashMap::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let wrong = |why: &str| format!("line {}: {why}", i + 1);
        let (name, value) = line.split_once(':').ok_or_else(|| wrong("no \":\""))?;
        let name = name.trim().to_lowercase();
        let (least, most, unit) = match name.as_str() {
            "quiet" => (0.0, 100.0, "%"),
            "start" => (0.0, 3000.0, "ms"),
            "down" | "up" => (20.0, 10_000.0, "ms"),
            "hold" => (0.0, 10_000.0, "ms"),
            "open mic" => (2000.0, 600_000.0, "ms"),
            _ => return Err(wrong("I don't know that setting")),
        };
        let mut words = value.split_whitespace();
        let number = words.next().and_then(|w| w.parse::<f32>().ok());
        let good = number.filter(|n| (least..=most).contains(n) && words.next() == Some(unit));
        let number = good.ok_or_else(|| wrong(&format!("needs a number from {least} to {most}, then {unit}")))?;
        found.insert(name, number);
    }
    let get = |name: &str| found.get(name).copied().ok_or_else(|| format!("{name:?} is missing"));
    let steps = |name: &str| get(name).map(|ms| (ms / STEP).round() as u32);
    Ok(Settings {
        // Never quite silent, because the fade is in decibels.
        quiet: (get("quiet")? / 100.0).max(0.001),
        start: steps("start")?,
        down: steps("down")?.max(1),
        up: steps("up")?.max(1),
        hold: steps("hold")?,
        open_mic: steps("open mic")?,
    })
}

static SETTINGS: LazyLock<RwLock<Settings>> =
    LazyLock::new(|| RwLock::new(parse(SHIPPED).expect("duck.txt is checked by a test")));

pub fn settings() -> Settings {
    *SETTINGS.read().unwrap_or_else(PoisonError::into_inner)
}

/// Takes over a changed file (a test bot). `Ok` says what it read.
pub fn apply(text: &str) -> Result<String, String> {
    let new = parse(text)?;
    *SETTINGS.write().unwrap_or_else(PoisonError::into_inner) = new;
    Ok(format!("{new:?}"))
}

/// One person's sound.
#[derive(Debug, Clone, Default)]
struct Person {
    /// Steps it has gone on.
    sound: u32,
    /// Steps since the last packet.
    quiet: u32,
    /// Their microphone is open: it doesn't count until it has been silent for a while.
    open: bool,
}

/// The volume, one step every 20 ms.
#[derive(Debug, Clone, Default)]
pub struct Ducker {
    /// How far down it is: 0 is full volume, 1 is `quiet`.
    depth: f32,
    /// Steps left before the music may come back.
    hold: u32,
    /// Everyone who made a sound lately, by the number Discord gives their stream.
    people: HashMap<u32, Person>,
    volume: Option<f32>,
}

impl Ducker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn volume(&self) -> f32 {
        self.volume.unwrap_or(1.0)
    }

    /// One step; `heard`: whose sound arrived since the last one. Returns the new volume if it changed.
    pub fn step(&mut self, heard: &[u32], set: &Settings) -> Option<f32> {
        for id in heard {
            self.people.entry(*id).or_default();
        }
        let mut talking = false;
        for (id, person) in &mut self.people {
            let now = heard.contains(id);
            person.quiet = if now { 0 } else { person.quiet + 1 };
            if person.quiet > GAP {
                person.sound = 0;
            } else {
                person.sound += 1;
            }
            if person.sound >= set.open_mic {
                person.open = true;
            } else if person.quiet > FORGIVEN {
                person.open = false;
            }
            // Once it's down, any sound keeps it there: short words belong to the same conversation.
            let counts = person.sound >= set.start + GAP || (now && self.hold > 0);
            talking |= counts && !person.open;
        }
        self.people.retain(|_, person| person.quiet < GONE);

        self.hold = if talking {
            set.hold.max(1)
        } else {
            self.hold.saturating_sub(1)
        };
        self.depth = if self.hold > 0 {
            (self.depth + 1.0 / set.down as f32).min(1.0)
        } else {
            (self.depth - 1.0 / set.up as f32).max(0.0)
        };
        // Even steps in decibels: that's what sounds like an even fade.
        let volume = set.quiet.powf(self.depth);
        let changed = volume != self.volume();
        self.volume = Some(volume);
        changed.then_some(volume)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 40%, 400 ms to start, 200 ms down, 1 s up, 800 ms hold, 10 s for an open microphone.
    const SET: Settings = Settings {
        quiet: 0.4,
        start: 20,
        down: 10,
        up: 50,
        hold: 40,
        open_mic: 500,
    };
    const A: &[u32] = &[1];
    const NOBODY: &[u32] = &[];

    fn steps(ducker: &mut Ducker, heard: &[u32], count: u32) {
        for _ in 0..count {
            ducker.step(heard, &SET);
        }
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }

    /// The music is down because of person 1.
    fn ducked() -> Ducker {
        let mut ducker = Ducker::new();
        steps(&mut ducker, A, 60);
        assert!(near(ducker.volume(), 0.4));
        ducker
    }

    #[test]
    fn the_shipped_settings_are_readable() {
        let set = parse(SHIPPED).unwrap();
        assert!(set.quiet > 0.1 && set.quiet < 1.0);
    }

    #[test]
    fn mistakes_name_their_line() {
        assert!(parse("Quiet: lots").unwrap_err().starts_with("line 1"));
        assert!(parse("\nStart: 400").unwrap_err().starts_with("line 2"), "no unit");
        assert!(parse("Quiet: 140 %").unwrap_err().contains("100"));
        assert!(parse("Loud: 3 ms").unwrap_err().contains("don't know"));
        assert!(parse("Quiet: 40 %").unwrap_err().contains("missing"));
    }

    #[test]
    fn silence_leaves_the_volume_alone() {
        let mut ducker = Ducker::new();
        assert_eq!(ducker.step(NOBODY, &SET), None);
        assert_eq!(ducker.volume(), 1.0);
    }

    #[test]
    fn a_short_sound_changes_nothing() {
        let mut ducker = Ducker::new();
        for _ in 0..10 {
            steps(&mut ducker, A, SET.start - 1);
            steps(&mut ducker, NOBODY, GAP + 1);
            assert_eq!(ducker.volume(), 1.0, "short sounds don't add up either");
        }
    }

    #[test]
    fn two_peoples_short_sounds_dont_add_up() {
        let mut ducker = Ducker::new();
        for person in 1..10 {
            steps(&mut ducker, &[person], SET.start - 1);
        }
        assert_eq!(ducker.volume(), 1.0);
    }

    #[test]
    fn uneven_packets_are_still_one_sound() {
        let mut ducker = Ducker::new();
        for _ in 0..SET.start {
            steps(&mut ducker, A, 1);
            steps(&mut ducker, NOBODY, 1);
        }
        assert!(ducker.volume() < 1.0);
    }

    #[test]
    fn it_fades_down_in_even_steps_and_stops_at_quiet() {
        let mut ducker = Ducker::new();
        steps(&mut ducker, A, SET.start + GAP - 1);
        assert_eq!(ducker.volume(), 1.0);
        let one = ducker.step(A, &SET).unwrap();
        let two = ducker.step(A, &SET).unwrap();
        assert!(one > 0.8 && near(one / 1.0, two / one), "{one} {two}");
        steps(&mut ducker, A, SET.down);
        assert!(near(ducker.volume(), 0.4));
        assert_eq!(ducker.step(A, &SET), None, "already down: nothing to change");
    }

    #[test]
    fn it_stays_down_between_words() {
        let mut ducker = ducked();
        steps(&mut ducker, NOBODY, SET.hold - 1);
        steps(&mut ducker, A, 1);
        steps(&mut ducker, NOBODY, SET.hold - 1);
        assert!(near(ducker.volume(), 0.4), "each word starts the wait again");
    }

    #[test]
    fn it_comes_back_to_exactly_full() {
        let mut ducker = ducked();
        steps(&mut ducker, NOBODY, SET.hold + SET.up / 2);
        assert!(ducker.volume() > 0.45 && ducker.volume() < 0.95, "still coming back");
        steps(&mut ducker, NOBODY, SET.up);
        assert_eq!(ducker.volume(), 1.0);
    }

    #[test]
    fn an_open_microphone_stops_counting_but_others_still_do() {
        let mut ducker = Ducker::new();
        steps(&mut ducker, A, SET.open_mic + SET.hold + SET.up);
        assert_eq!(ducker.volume(), 1.0, "the music came back");
        // A short gap in the noise doesn't start it all over.
        steps(&mut ducker, NOBODY, GAP + 1);
        steps(&mut ducker, A, 60);
        assert_eq!(ducker.volume(), 1.0);
        steps(&mut ducker, &[1, 2], 60);
        assert!(near(ducker.volume(), 0.4), "someone else talks");
    }

    #[test]
    fn an_open_microphone_gets_another_chance() {
        let mut ducker = Ducker::new();
        steps(&mut ducker, A, SET.open_mic + SET.hold + SET.up);
        steps(&mut ducker, NOBODY, FORGIVEN + 1);
        steps(&mut ducker, A, 60);
        assert!(near(ducker.volume(), 0.4));
    }

    #[test]
    fn people_who_left_are_forgotten() {
        let mut ducker = ducked();
        steps(&mut ducker, NOBODY, GONE + 1);
        assert!(ducker.people.is_empty());
    }
}
