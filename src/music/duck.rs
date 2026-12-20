//! Ducking (#51): the music goes quieter while someone talks and comes back after. Only the volume over time is here;
//! `player` tells it every 20 ms whose packets arrived and how big they were.
//!
//! It never decrypts a voice, but the size tells enough: Discord spends far more data on a voice than on a keyboard or a
//! chair. Measured with Nathan (Dec 19): talking stays at 200 to 240 bytes, noise at 100 to 145 with a jump for a packet
//! or two, and each sound ends with 200 ms of empty packets of 47.
//!
//! The numbers are in `duck.txt`, built into the bot; a test bot follows the file as it's saved (`eq::follow`).

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, PoisonError, RwLock};

/// The settings the bot ships with.
const SHIPPED: &str = include_str!("duck.txt");
/// The length of a step, in ms.
const STEP: f32 = 20.0;
/// Steps without sound that don't break it off: packets don't arrive exactly every 20 ms.
const GAP: u32 = 5;
/// How many of someone's latest packets decide whether it's a voice (200 ms).
const WINDOW: usize = 10;
/// The part of a packet that isn't sound: headers and encryption.
const OVERHEAD: usize = 44;
/// Sound this small is Discord saying "silence".
const EMPTY: usize = 4;
/// Steps of silence after which an open microphone gets another chance (2 s).
const FORGIVEN: u32 = 100;
/// Steps of silence after which someone is forgotten (a minute).
const GONE: u32 = 3000;

/// How it behaves. Times are in steps, which is also packets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// The music's volume while someone talks (1 is full).
    quiet: f32,
    /// How big a packet of a voice is, as a part of what the channel's bitrate allows.
    voice: f32,
    /// How many of the last packets must be that big.
    start: usize,
    /// How long smaller sound must go on to count as talking too.
    long: u32,
    /// Smaller sound that goes on this long without a pause is a microphone left open.
    open_mic: u32,
    /// How long going down and coming back take.
    down: u32,
    up: u32,
    /// How long it stays down after the last voice, so it doesn't pump between sentences.
    hold: u32,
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
            "voice" => (10.0, 200.0, "%"),
            "start" => (20.0, 200.0, "ms"),
            "long" => (200.0, 600_000.0, "ms"),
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
        voice: get("voice")? / 100.0,
        start: steps("start")? as usize,
        long: steps("long")?,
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
    /// Whether each of their latest packets was as big as a voice's.
    big: VecDeque<bool>,
    /// Steps any sound has gone on.
    sound: u32,
    /// Steps since the last packet with sound in it.
    quiet: u32,
    /// Their microphone is open: small sound doesn't count until it has been silent for a while.
    open: bool,
}

/// The volume, one step every 20 ms.
#[derive(Debug, Clone)]
pub struct Ducker {
    /// The channel's bitrate, in bits a second.
    bitrate: u32,
    /// How far down it is: 0 is full volume, 1 is `quiet`.
    depth: f32,
    /// Steps left before the music may come back.
    hold: u32,
    /// Everyone who made a sound lately, by the number Discord gives their stream.
    people: HashMap<u32, Person>,
    volume: f32,
}

impl Ducker {
    pub fn new(bitrate: u32) -> Self {
        Self {
            bitrate,
            depth: 0.0,
            hold: 0,
            people: HashMap::new(),
            volume: 1.0,
        }
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// One step; `heard`: who sent each packet since the last one, and its size. Returns the new volume if it changed.
    pub fn step(&mut self, heard: &[(u32, usize)], set: &Settings) -> Option<f32> {
        // What fits in 20 ms, in bytes.
        let voice = self.bitrate as f32 / 400.0 * set.voice;
        for person in self.people.values_mut() {
            person.quiet += 1;
        }
        for (id, size) in heard {
            let person = self.people.entry(*id).or_default();
            let size = size.saturating_sub(OVERHEAD);
            if size > EMPTY {
                person.quiet = 0;
            }
            person.big.push_back(size as f32 >= voice);
            if person.big.len() > WINDOW {
                person.big.pop_front();
            }
        }
        let mut talking = false;
        for person in self.people.values_mut() {
            if person.quiet > GAP {
                person.sound = 0;
                person.big.clear();
            } else {
                person.sound += 1;
            }
            if person.sound >= set.open_mic {
                person.open = true;
            } else if person.quiet > FORGIVEN {
                person.open = false;
            }
            let big = person.big.iter().filter(|big| **big).count();
            // Once it's down, less is enough to keep it there: short words belong to the same conversation.
            let needed = if self.hold > 0 {
                set.start.div_ceil(2)
            } else {
                set.start
            };
            talking |= big >= needed || (person.sound >= set.long && !person.open);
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
        let before = self.volume;
        self.volume = set.quiet.powf(self.depth);
        (self.volume != before).then_some(self.volume)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET: Settings = Settings {
        quiet: 0.4,
        voice: 0.91,
        start: 7,
        long: 100,
        open_mic: 500,
        down: 10,
        up: 50,
        hold: 40,
    };
    /// What Nathan's recording was made at.
    const BITRATE: u32 = 64_000;
    const VOICE: usize = 220;
    const NOISE: usize = 115;

    /// Parts of that recording (Dec 19): packet sizes, nothing else.
    const TALKING: [&[usize]; 3] = [
        &[
            117, 120, 150, 206, 234, 239, 230, 226, 227, 220, 218, 225, 226, 228, 227, 228, 224, 223, 228, 223, 226,
            221,
        ],
        &[
            128, 165, 216, 240, 235, 220, 208, 213, 228, 228, 216, 215, 221, 223, 214, 218, 224, 221, 220, 211, 211,
            209,
        ],
        &[
            102, 144, 188, 133, 178, 235, 230, 186, 142, 116, 106, 107, 106, 148, 223, 225, 189, 219, 218, 218, 211,
            207, 210,
        ],
    ];
    const KEYS_AND_CHAIR: [&[usize]; 7] = [
        &[
            157, 187, 143, 105, 107, 101, 127, 127, 105, 101, 101, 101, 101, 101, 47, 47, 47, 47, 47, 47, 47, 47, 47,
            47,
        ],
        &[
            102, 124, 210, 219, 188, 212, 202, 178, 156, 223, 215, 160, 177, 154, 136, 142, 107, 107, 105, 102, 102,
            102, 102,
        ],
        &[
            102, 123, 132, 118, 114, 115, 119, 137, 141, 117, 124, 132, 158, 143, 133, 132, 128, 117, 118, 119, 119,
            149, 175, 198, 168,
        ],
        &[
            158, 146, 161, 147, 189, 212, 185, 141, 130, 142, 129, 122, 126, 126, 129, 119, 155, 193, 126, 133, 122,
            157, 130,
        ],
        &[
            102, 119, 180, 215, 216, 139, 115, 107, 107, 105, 108, 105, 103, 106, 106, 101, 107, 47, 47, 47, 47, 47, 47,
        ],
        &[
            216, 216, 154, 117, 113, 111, 108, 117, 103, 102, 102, 102, 102, 47, 47, 47, 47, 47, 47, 47, 47, 47,
        ],
        &[
            147, 144, 157, 166, 144, 127, 106, 106, 110, 106, 107, 102, 103, 102, 102, 102, 107, 47, 47, 47, 47, 47,
        ],
    ];

    fn new() -> Ducker {
        Ducker::new(BITRATE)
    }

    /// `count` steps of one packet each from `person`.
    fn sends(ducker: &mut Ducker, person: u32, size: usize, count: u32) {
        for _ in 0..count {
            ducker.step(&[(person, size)], &SET);
        }
    }

    fn silence(ducker: &mut Ducker, count: u32) {
        for _ in 0..count {
            ducker.step(&[], &SET);
        }
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }

    /// The music is down because of person 1.
    fn ducked() -> Ducker {
        let mut ducker = new();
        sends(&mut ducker, 1, VOICE, 30);
        assert!(near(ducker.volume(), 0.4));
        ducker
    }

    #[test]
    fn the_shipped_settings_are_readable() {
        let set = parse(SHIPPED).unwrap();
        assert!(set.quiet > 0.1 && set.quiet < 1.0 && set.start <= WINDOW);
    }

    #[test]
    fn mistakes_name_their_line() {
        assert!(parse("Quiet: lots").unwrap_err().starts_with("line 1"));
        assert!(parse("\nStart: 100").unwrap_err().starts_with("line 2"), "no unit");
        assert!(parse("Quiet: 140 %").unwrap_err().contains("100"));
        assert!(parse("Loud: 3 ms").unwrap_err().contains("don't know"));
        assert!(parse("Quiet: 40 %").unwrap_err().contains("missing"));
    }

    #[test]
    fn the_recorded_talking_ducks_within_half_a_second_and_the_noise_never() {
        let set = parse(SHIPPED).unwrap();
        let lowest = |sizes: &[usize]| {
            let mut ducker = new();
            sizes.iter().take(25).for_each(|size| {
                ducker.step(&[(1, *size)], &set);
            });
            ducker.volume()
        };
        for sizes in TALKING {
            assert!(lowest(sizes) < 1.0, "{sizes:?}");
        }
        for sizes in KEYS_AND_CHAIR {
            assert_eq!(lowest(sizes), 1.0, "{sizes:?}");
        }
    }

    #[test]
    fn a_voice_depends_on_the_channels_bitrate() {
        let mut low = Ducker::new(32_000);
        sends(&mut low, 1, 44 + 75, 10);
        assert!(low.volume() < 1.0, "a voice at 32 kbps is this big");
        let mut high = Ducker::new(128_000);
        sends(&mut high, 1, VOICE, 10);
        assert_eq!(high.volume(), 1.0, "at 128 kbps it would be bigger");
    }

    #[test]
    fn nothing_happens_without_sound() {
        let mut ducker = new();
        assert_eq!(ducker.step(&[], &SET), None);
        sends(&mut ducker, 1, 47, SET.long * 2);
        assert_eq!(ducker.volume(), 1.0, "empty packets aren't sound");
    }

    #[test]
    fn two_peoples_packets_dont_add_up() {
        let mut ducker = new();
        for person in 1..20 {
            sends(&mut ducker, person, VOICE, SET.start as u32 - 1);
        }
        assert_eq!(ducker.volume(), 1.0);
    }

    #[test]
    fn uneven_packets_are_still_one_voice() {
        let mut ducker = new();
        for _ in 0..SET.start {
            ducker.step(&[(1, VOICE), (1, VOICE)], &SET);
            ducker.step(&[], &SET);
        }
        assert!(ducker.volume() < 1.0);
    }

    #[test]
    fn small_sound_counts_once_it_goes_on_for_long() {
        let mut ducker = new();
        sends(&mut ducker, 1, NOISE, SET.long - 1);
        assert_eq!(ducker.volume(), 1.0);
        sends(&mut ducker, 1, NOISE, 10);
        assert!(ducker.volume() < 1.0);
    }

    #[test]
    fn it_fades_down_in_even_steps_and_stops_at_quiet() {
        let mut ducker = new();
        sends(&mut ducker, 1, VOICE, SET.start as u32 - 1);
        assert_eq!(ducker.volume(), 1.0);
        let one = ducker.step(&[(1, VOICE)], &SET).unwrap();
        let two = ducker.step(&[(1, VOICE)], &SET).unwrap();
        assert!(one > 0.8 && near(one, two / one), "{one} {two}");
        sends(&mut ducker, 1, VOICE, SET.down);
        assert!(near(ducker.volume(), 0.4));
        assert_eq!(
            ducker.step(&[(1, VOICE)], &SET),
            None,
            "already down: nothing to change"
        );
    }

    #[test]
    fn short_words_keep_it_down_but_a_keyboard_doesnt() {
        let mut ducker = ducked();
        silence(&mut ducker, SET.hold - 1);
        sends(&mut ducker, 1, VOICE, SET.start.div_ceil(2) as u32);
        silence(&mut ducker, SET.hold - 1);
        assert!(near(ducker.volume(), 0.4), "each word starts the wait again");
        for _ in 0..4 {
            sends(&mut ducker, 1, NOISE, 20);
            silence(&mut ducker, 10);
        }
        assert!(ducker.volume() > 0.9);
    }

    #[test]
    fn it_comes_back_to_exactly_full() {
        let mut ducker = ducked();
        silence(&mut ducker, SET.hold + SET.up / 2);
        assert!(ducker.volume() > 0.45 && ducker.volume() < 0.95, "still coming back");
        silence(&mut ducker, SET.up);
        assert_eq!(ducker.volume(), 1.0);
    }

    #[test]
    fn an_open_microphone_stops_counting_but_voices_still_do() {
        let mut ducker = new();
        sends(&mut ducker, 1, NOISE, SET.open_mic + SET.hold + SET.up);
        assert_eq!(ducker.volume(), 1.0, "the music came back");
        // A short gap in the noise doesn't start it all over.
        silence(&mut ducker, GAP + 1);
        sends(&mut ducker, 1, NOISE, SET.long + 10);
        assert_eq!(ducker.volume(), 1.0);
        sends(&mut ducker, 1, VOICE, 30);
        assert!(near(ducker.volume(), 0.4), "they talk over the noise");
    }

    #[test]
    fn an_open_microphone_gets_another_chance() {
        let mut ducker = new();
        sends(&mut ducker, 1, NOISE, SET.open_mic + SET.hold + SET.up);
        silence(&mut ducker, FORGIVEN + 1);
        sends(&mut ducker, 1, NOISE, SET.long + 20);
        assert!(near(ducker.volume(), 0.4));
    }

    #[test]
    fn people_who_left_are_forgotten() {
        let mut ducker = ducked();
        silence(&mut ducker, GONE + 1);
        assert!(ducker.people.is_empty());
    }
}
