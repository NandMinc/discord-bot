//! Ducking (#51): the music goes quiet while someone talks and comes back after. Only the volume over time is here;
//! `player` tells it whether anyone is talking, every 20 ms.

/// The music's volume while someone talks (1 is full).
const QUIET: f32 = 0.2;
/// How fast it goes down: 100 ms, so the first word is heard.
const DOWN: f32 = (1.0 - QUIET) / 5.0;
/// How fast it comes back: 1 s.
const UP: f32 = (1.0 - QUIET) / 50.0;
/// How long it stays down after the last sound: 800 ms, so it doesn't pump between words.
const HOLD: u32 = 40;
/// Sound shorter than this (400 ms) never counts as talking; with GAP, talking counts after 500 ms. Shorter is a click, a cough or a microphone that
/// lit up for a moment (Nathan found ducking too touchy without this).
const TALKING: u32 = 20;
/// Steps without sound that don't break it off: packets don't arrive exactly every 20 ms.
const GAP: u32 = 5;

/// The volume, one step every 20 ms.
#[derive(Debug, Clone, PartialEq)]
pub struct Ducker {
    volume: f32,
    /// Steps left before the music may come back.
    hold: u32,
    /// Steps the current sound has gone on.
    sound: u32,
    /// Steps since the last packet.
    quiet: u32,
}

impl Ducker {
    pub fn new() -> Self {
        Self {
            volume: 1.0,
            hold: 0,
            sound: 0,
            quiet: 0,
        }
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// One step; `heard`: sound arrived since the last one. Returns the new volume if it changed.
    pub fn step(&mut self, heard: bool) -> Option<f32> {
        if heard {
            self.quiet = 0;
            self.sound += 1;
        } else {
            self.quiet += 1;
            if self.quiet > GAP {
                self.sound = 0;
            } else if self.sound > 0 {
                self.sound += 1;
            }
        }
        // Once it's down, any sound keeps it there: short words belong to the same conversation.
        let talking = self.sound >= TALKING + GAP || (heard && self.hold > 0);
        self.hold = if talking { HOLD } else { self.hold.saturating_sub(1) };
        let before = self.volume;
        self.volume = if self.hold > 0 {
            (self.volume - DOWN).max(QUIET)
        } else {
            // Exactly 1 at the end: then songbird passes the sound on untouched.
            (self.volume + UP).min(1.0)
        };
        (self.volume != before).then_some(self.volume)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(ducker: &mut Ducker, talking: bool, count: u32) {
        for _ in 0..count {
            ducker.step(talking);
        }
    }

    #[test]
    fn silence_leaves_the_volume_alone() {
        let mut ducker = Ducker::new();
        assert_eq!(ducker.step(false), None);
        assert_eq!(ducker.volume(), 1.0);
    }

    /// Someone who has been talking just long enough to count.
    fn about_to_duck() -> Ducker {
        let mut ducker = Ducker::new();
        steps(&mut ducker, true, TALKING + GAP - 1);
        assert_eq!(ducker.volume(), 1.0);
        ducker
    }

    #[test]
    fn a_short_sound_changes_nothing() {
        let mut ducker = Ducker::new();
        for _ in 0..10 {
            steps(&mut ducker, true, TALKING - 1);
            steps(&mut ducker, false, GAP + 1);
            assert_eq!(ducker.volume(), 1.0, "short sounds don't add up either");
        }
    }

    #[test]
    fn uneven_packets_are_still_one_sound() {
        let mut ducker = Ducker::new();
        for _ in 0..TALKING {
            steps(&mut ducker, true, 1);
            steps(&mut ducker, false, 1);
        }
        assert!(ducker.volume() < 1.0);
    }

    #[test]
    fn talking_brings_it_down_within_a_moment() {
        let mut ducker = about_to_duck();
        let first = ducker.step(true).unwrap();
        assert!(first < 1.0 && first > QUIET, "a fade, not a jump");
        steps(&mut ducker, true, 5);
        assert_eq!(ducker.volume(), QUIET);
        assert_eq!(ducker.step(true), None, "already down: nothing to change");
    }

    #[test]
    fn it_stays_down_between_words() {
        let mut ducker = about_to_duck();
        steps(&mut ducker, true, 10);
        steps(&mut ducker, false, HOLD - 1);
        assert_eq!(ducker.volume(), QUIET);
        steps(&mut ducker, true, 1);
        steps(&mut ducker, false, HOLD - 1);
        assert_eq!(ducker.volume(), QUIET, "each word starts the wait again");
    }

    #[test]
    fn it_comes_back_to_exactly_full() {
        let mut ducker = about_to_duck();
        steps(&mut ducker, true, 10);
        steps(&mut ducker, false, HOLD + 25);
        assert!(ducker.volume() > QUIET && ducker.volume() < 1.0, "still coming back");
        steps(&mut ducker, false, 60);
        assert_eq!(ducker.volume(), 1.0);
    }
}
