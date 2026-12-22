//! How the music sounds (#51). `/eq` picks one of the presets for a server: `tuned`, the normal one, set by Matt's ear
//! (`eq.txt`); `none`, the original; and `phonk` (`phonk.txt`), which the command doesn't suggest. The files are in
//! Equalizer APO's format. The equalizer wraps each song's decoder, so songbird gets sound that's already tuned.
//!
//! The files are built into the bot. A test bot (`tools/dev.mjs`) reads `eq.txt` from disk instead and follows every
//! change within a second, so it can be tuned while music plays.

use std::f64::consts::{FRAC_1_SQRT_2, TAU};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};
use std::time::Duration;

use songbird::input::Input;
use symphonia::core::audio::{AsAudioBufferRef, AudioBuffer, AudioBufferRef, Signal};
use symphonia::core::codecs::{CodecDescriptor, CodecParameters, Decoder, DecoderOptions, FinalizeResult};
use symphonia::core::errors::{Result as DecodeResult, unsupported_error};
use symphonia::core::formats::Packet;

/// The tunings the bot ships with.
const SHIPPED: &str = include_str!("eq.txt");
const PHONK: &str = include_str!("phonk.txt");

/// A track's full volume, a hair under 1: at exactly 1 songbird sends the original sound on without decoding it, so it
/// would skip the equalizer, and the level that comes with it.
pub const FULL: f32 = 0.999;

/// What `/eq` can pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Preset {
    /// The original, about as loud as `Tuned`.
    None,
    #[default]
    Tuned,
    Phonk,
}

impl Preset {
    const ALL: [Self; 3] = [Self::None, Self::Tuned, Self::Phonk];

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Tuned => "tuned",
            Self::Phonk => "phonk",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim();
        Self::ALL.into_iter().find(|p| p.name().eq_ignore_ascii_case(name))
    }

    /// What the command suggests. Not phonk: it works for those who know (Nathan wants it hidden).
    pub fn suggested() -> [&'static str; 2] {
        [Self::None.name(), Self::Tuned.name()]
    }

    fn tuning(self) -> Tuning {
        static PHONK_TUNING: LazyLock<Tuning> = LazyLock::new(|| parse(PHONK).unwrap_or_default());
        let tuned = || TUNING.read().unwrap_or_else(PoisonError::into_inner).clone();
        match self {
            Self::None => tuned().original(),
            Self::Tuned => tuned(),
            Self::Phonk => PHONK_TUNING.clone(),
        }
    }
}

/// One server's preset, shared with the decoder of the song that's playing, so a change is heard at once.
#[derive(Debug, Clone)]
pub struct Sound(Arc<AtomicU8>);

impl Sound {
    pub fn new(preset: Preset) -> Self {
        Self(Arc::new(AtomicU8::new(preset as u8)))
    }

    pub fn get(&self) -> Preset {
        let now = self.0.load(Ordering::Relaxed);
        Preset::ALL.into_iter().find(|p| *p as u8 == now).unwrap_or_default()
    }

    pub fn set(&self, preset: Preset) {
        self.0.store(preset as u8, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    Peak,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Filter {
    shape: Shape,
    hz: f64,
    db: f64,
    q: f64,
}

/// A whole tuning. The default is flat: the sound as it comes.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tuning {
    preamp_db: f64,
    filters: Vec<Filter>,
}

impl Tuning {
    #[cfg(test)]
    fn is_flat(&self) -> bool {
        self.preamp_db == 0.0 && self.filters.is_empty()
    }

    /// The untuned sound, about as loud as the tuned one: whatever is louder seems better, so comparing needs that.
    /// Music has roughly as much power in each octave, so this averages the power over the octaves that count most.
    fn original(&self) -> Self {
        const STEPS: u32 = 60;
        const RATE: f64 = 48_000.0;
        let filters: Vec<Biquad> = self.filters.iter().map(|f| Biquad::new(f, RATE)).collect();
        let power = |step: u32| {
            let hz = 100.0 * 100f64.powf(f64::from(step) / f64::from(STEPS)); // 100 Hz to 10 kHz
            filters.iter().map(|f| f.power(hz, RATE)).product::<f64>()
        };
        let average = (0..=STEPS).map(power).sum::<f64>() / f64::from(STEPS + 1);
        Self {
            preamp_db: self.preamp_db + 10.0 * average.log10(),
            filters: Vec::new(),
        }
    }
}

/// The number after `name` in a line's words, within limits.
fn number(words: &[&str], name: &str, limits: std::ops::RangeInclusive<f64>) -> Result<Option<f64>, String> {
    let Some(at) = words.iter().position(|w| w.eq_ignore_ascii_case(name)) else {
        return Ok(None);
    };
    let value: Option<f64> = words.get(at + 1).and_then(|w| w.parse().ok());
    match value {
        Some(value) if limits.contains(&value) => Ok(Some(value)),
        _ => Err(format!(
            "{name} needs a number from {} to {}",
            limits.start(),
            limits.end()
        )),
    }
}

fn filter(words: &[&str]) -> Result<Option<Filter>, String> {
    match words.first() {
        Some(w) if w.eq_ignore_ascii_case("off") => return Ok(None),
        Some(w) if w.eq_ignore_ascii_case("on") => {}
        _ => return Err("a filter starts with ON or OFF".into()),
    }
    let kind = words.get(1).map(|w| w.to_ascii_uppercase()).unwrap_or_default();
    let shape = match kind.as_str() {
        "PK" | "PEQ" => Shape::Peak,
        "LS" | "LSC" => Shape::LowShelf,
        "HS" | "HSC" => Shape::HighShelf,
        "LP" | "LPQ" => Shape::LowPass,
        "HP" | "HPQ" => Shape::HighPass,
        _ => return Err(format!("{kind:?} isn't a filter I know (PK, LSC, HSC, LPQ, HPQ)")),
    };
    Ok(Some(Filter {
        shape,
        hz: number(words, "Fc", 10.0..=20_000.0)?.ok_or("a filter needs Fc")?,
        db: number(words, "Gain", -30.0..=30.0)?.unwrap_or(0.0),
        q: number(words, "Q", 0.05..=30.0)?.unwrap_or(FRAC_1_SQRT_2),
    }))
}

/// Reads a tuning. Without a `Preamp` line, the sound is turned down by the largest boost, so it can't distort.
/// `Bypass: ON` switches everything off, to compare. `Err` names the line.
pub fn parse(text: &str) -> Result<Tuning, String> {
    let mut tuning = Tuning::default();
    let (mut preamp, mut bypass) = (None, false);
    for (i, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let wrong = |why: String| format!("line {}: {why}", i + 1);
        let (name, rest) = line.split_once(':').ok_or_else(|| wrong("no \":\"".into()))?;
        let words: Vec<&str> = rest.split_whitespace().collect();
        match name
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str()
        {
            "preamp" => {
                let db: Option<f64> = words.first().and_then(|w| w.parse().ok());
                let db = db.filter(|db| (-40.0..=12.0).contains(db));
                preamp = Some(db.ok_or_else(|| wrong("Preamp needs a number from -40 to 12".into()))?);
            }
            "bypass" => bypass = words.first().is_some_and(|w| w.eq_ignore_ascii_case("on")),
            "filter" => tuning.filters.extend(filter(&words).map_err(wrong)?),
            other => return Err(wrong(format!("I don't know {other:?}"))),
        }
    }
    if bypass {
        return Ok(Tuning::default());
    }
    let boost = tuning.filters.iter().map(|f| f.db).fold(0.0, f64::max);
    tuning.preamp_db = preamp.unwrap_or(0.0 - boost);
    Ok(tuning)
}

static TUNING: LazyLock<RwLock<Tuning>> = LazyLock::new(|| RwLock::new(parse(SHIPPED).unwrap_or_default()));
/// Goes up with every change, so decoders notice without taking the lock for each packet.
static VERSION: AtomicU64 = AtomicU64::new(1);

fn set(tuning: Tuning) {
    *TUNING.write().unwrap_or_else(PoisonError::into_inner) = tuning;
    VERSION.fetch_add(1, Ordering::Release);
}

/// Takes over a changed `eq.txt` (a test bot). `Ok` says what it read.
pub fn apply(text: &str) -> Result<String, String> {
    let tuning = parse(text)?;
    let what = format!("{} filters, preamp {:.1} dB", tuning.filters.len(), tuning.preamp_db);
    set(tuning);
    Ok(what)
}

/// Follows a settings file on disk, for a test bot. A mistake in it is printed, and the last good settings stay.
pub async fn follow(path: PathBuf, apply: fn(&str) -> Result<String, String>) {
    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut last = None;
    loop {
        if let Ok(text) = tokio::fs::read_to_string(&path).await
            && last.as_ref() != Some(&text)
        {
            match apply(&text) {
                Ok(what) => println!("{name}: {what}"),
                Err(why) => println!("{name}: {why}; keeping the last one"),
            }
            last = Some(text);
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

/// One filter at work on one channel (a biquad; the formulas are Robert Bristow-Johnson's cookbook).
#[derive(Debug, Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn new(filter: &Filter, rate: f64) -> Self {
        // Just under half the sample rate is the highest there is.
        let w = TAU * filter.hz.min(rate * 0.49) / rate;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * filter.q);
        let amp = 10f64.powf(filter.db / 40.0);
        let root = 2.0 * amp.sqrt() * alpha;
        let (b, a) = match filter.shape {
            Shape::Peak => (
                [1.0 + alpha * amp, -2.0 * cos, 1.0 - alpha * amp],
                [1.0 + alpha / amp, -2.0 * cos, 1.0 - alpha / amp],
            ),
            Shape::LowShelf => (
                [
                    amp * ((amp + 1.0) - (amp - 1.0) * cos + root),
                    2.0 * amp * ((amp - 1.0) - (amp + 1.0) * cos),
                    amp * ((amp + 1.0) - (amp - 1.0) * cos - root),
                ],
                [
                    (amp + 1.0) + (amp - 1.0) * cos + root,
                    -2.0 * ((amp - 1.0) + (amp + 1.0) * cos),
                    (amp + 1.0) + (amp - 1.0) * cos - root,
                ],
            ),
            Shape::HighShelf => (
                [
                    amp * ((amp + 1.0) + (amp - 1.0) * cos + root),
                    -2.0 * amp * ((amp - 1.0) + (amp + 1.0) * cos),
                    amp * ((amp + 1.0) + (amp - 1.0) * cos - root),
                ],
                [
                    (amp + 1.0) - (amp - 1.0) * cos + root,
                    2.0 * ((amp - 1.0) - (amp + 1.0) * cos),
                    (amp + 1.0) - (amp - 1.0) * cos - root,
                ],
            ),
            Shape::LowPass => (
                [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0],
                [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
            ),
            Shape::HighPass => (
                [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0],
                [1.0 + alpha, -2.0 * cos, 1.0 - alpha],
            ),
        };
        Self {
            b: b.map(|b| b / a[0]),
            a: [a[1] / a[0], a[2] / a[0]],
            z: [0.0; 2],
        }
    }

    /// How much it changes the power of a tone.
    fn power(&self, hz: f64, rate: f64) -> f64 {
        let w = TAU * hz / rate;
        let size = |c0: f64, c1: f64, c2: f64| {
            let re = c0 + c1 * w.cos() + c2 * (2.0 * w).cos();
            let im = c1 * w.sin() + c2 * (2.0 * w).sin();
            re * re + im * im
        };
        size(self.b[0], self.b[1], self.b[2]) / size(1.0, self.a[0], self.a[1])
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// A tuning at work on one track.
#[derive(Default)]
struct Equalizer {
    /// The preset and version it was set up for.
    made_for: Option<(Preset, u64)>,
    rate: u32,
    gain: f64,
    /// For each channel, its filters.
    channels: Vec<Vec<Biquad>>,
}

impl Equalizer {
    fn set_up(&mut self, tuning: &Tuning, rate: u32, channels: usize) {
        let fresh: Vec<Biquad> = tuning.filters.iter().map(|f| Biquad::new(f, f64::from(rate))).collect();
        let old = std::mem::take(&mut self.channels);
        self.channels = vec![fresh; channels];
        // Changed while it plays: each filter goes on from where it was, so there's no click.
        for (new, old) in self.channels.iter_mut().zip(old) {
            for (new, old) in new.iter_mut().zip(old) {
                new.z = old.z;
            }
        }
        self.gain = 10f64.powf(tuning.preamp_db / 20.0);
        self.rate = rate;
    }

    fn run(&mut self, channel: usize, samples: &mut [f32]) {
        let filters = &mut self.channels[channel];
        for sample in samples {
            let tuned = filters.iter_mut().fold(f64::from(*sample) * self.gain, |x, f| f.run(x));
            *sample = tuned as f32;
        }
    }
}

/// A decoder whose sound comes out tuned.
struct Tuned {
    inner: Box<dyn Decoder>,
    sound: Sound,
    /// How much louder this song is played than others, in dB (`loudness.rs`).
    gain_db: f64,
    equalizer: Equalizer,
    out: AudioBuffer<f32>,
}

impl Tuned {
    fn new(inner: Box<dyn Decoder>, sound: Sound, gain_db: f64) -> Self {
        Self {
            inner,
            sound,
            gain_db,
            equalizer: Equalizer::default(),
            out: AudioBuffer::unused(),
        }
    }
}

impl Decoder for Tuned {
    /// Only ever made around another decoder.
    fn try_new(_: &CodecParameters, _: &DecoderOptions) -> DecodeResult<Self> {
        unsupported_error("the equalizer needs a decoder")
    }

    fn supported_codecs() -> &'static [CodecDescriptor] {
        &[]
    }

    fn reset(&mut self) {
        self.inner.reset();
        self.equalizer = Equalizer::default();
    }

    fn codec_params(&self) -> &CodecParameters {
        self.inner.codec_params()
    }

    fn decode(&mut self, packet: &Packet) -> DecodeResult<AudioBufferRef<'_>> {
        let decoded = self.inner.decode(packet)?;
        let spec = *decoded.spec();
        if self.out.capacity() < decoded.capacity() || *self.out.spec() != spec {
            self.out = decoded.make_equivalent();
        }
        decoded.convert(&mut self.out);

        let channels = spec.channels.count();
        let wanted = Some((self.sound.get(), VERSION.load(Ordering::Acquire)));
        let equalizer = &mut self.equalizer;
        if equalizer.made_for != wanted || equalizer.rate != spec.rate || equalizer.channels.len() != channels {
            equalizer.set_up(&self.sound.get().tuning(), spec.rate, channels);
            equalizer.gain *= 10f64.powf(self.gain_db / 20.0);
            equalizer.made_for = wanted;
        }
        for channel in 0..channels {
            equalizer.run(channel, self.out.chan_mut(channel));
        }
        Ok(self.out.as_audio_buffer_ref())
    }

    fn finalize(&mut self) -> FinalizeResult {
        self.inner.finalize()
    }

    fn last_decoded(&self) -> AudioBufferRef<'_> {
        self.out.as_audio_buffer_ref()
    }
}

/// Opens a song and puts the equalizer on it. `gain_db`: how much louder than usual to play it (`loudness.rs`).
pub async fn tune(input: Input, sound: Sound, gain_db: f64) -> Result<Input, String> {
    let codecs = songbird::input::codecs::get_codec_registry();
    let mut input = input
        .make_playable_async(codecs, songbird::input::codecs::get_probe())
        .await
        .map_err(|e| e.to_string())?;
    let parsed = input.parsed_mut().ok_or("it isn't playable")?;
    // A fresh decoder of the same kind goes inside; the one that's there hasn't decoded anything yet.
    let params = parsed.decoder.codec_params().clone();
    let inner = codecs
        .make(&params, &DecoderOptions::default())
        .map_err(|e| e.to_string())?;
    parsed.decoder = Box::new(Tuned::new(inner, sound, gain_db));
    Ok(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much louder (dB) a tone comes out.
    fn response(text: &str, hz: f64) -> f64 {
        let rate = 48_000;
        let mut equalizer = Equalizer::default();
        equalizer.set_up(&parse(text).unwrap(), rate, 1);
        let mut tone: Vec<f32> = (0..rate)
            .map(|i| (0.1 * (TAU * hz * f64::from(i) / f64::from(rate)).sin()) as f32)
            .collect();
        let power = |s: &[f32]| s[24_000..].iter().map(|x| f64::from(*x).powi(2)).sum::<f64>();
        let before = power(&tone);
        equalizer.run(0, &mut tone);
        10.0 * (power(&tone) / before).log10()
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.2
    }

    #[test]
    fn the_shipped_tunings_are_readable() {
        assert!(!parse(SHIPPED).unwrap().is_flat());
        assert!(!parse(PHONK).unwrap().is_flat());
    }

    #[test]
    fn a_peak_lifts_its_own_tones_only() {
        let text = "Preamp: 0 dB\nFilter 1: ON PK Fc 1000 Hz Gain 6 dB Q 1.4";
        assert!(near(response(text, 1000.0), 6.0));
        assert!(near(response(text, 50.0), 0.0));
        assert!(near(response(text, 15_000.0), 0.0));
    }

    #[test]
    fn shelves_lift_one_end() {
        let low = "Preamp: 0 dB\nFilter: ON LSC Fc 200 Hz Gain -5 dB Q 0.7";
        assert!(near(response(low, 30.0), -5.0) && near(response(low, 5000.0), 0.0));
        let high = "Preamp: 0 dB\nFilter: ON HSC Fc 3000 Hz Gain 4 dB";
        assert!(near(response(high, 15_000.0), 4.0) && near(response(high, 100.0), 0.0));
    }

    #[test]
    fn passes_cut_one_end() {
        assert!(response("Filter: ON HPQ Fc 100 Hz Q 0.7", 20.0) < -20.0);
        assert!(response("Filter: ON LPQ Fc 1000 Hz Q 0.7", 10_000.0) < -20.0);
    }

    #[test]
    fn a_boost_turns_the_rest_down_unless_told_otherwise() {
        let text = "Filter 1: ON PK Fc 1000 Hz Gain 6 dB Q 2\nFilter 2: ON PK Fc 100 Hz Gain -9 dB Q 2";
        assert!(near(response(text, 1000.0), 0.0), "never louder than the original");
        assert!(near(response(text, 15_000.0), -6.0));
        assert!(near(response(&format!("Preamp: -2 dB\n{text}"), 15_000.0), -2.0));
    }

    #[test]
    fn off_comments_and_bypass_change_nothing() {
        assert!(
            parse("# nothing\n\nFilter 1: OFF PK Fc 100 Hz Gain 3 dB Q 1")
                .unwrap()
                .is_flat()
        );
        assert!(
            parse("Bypass: ON\nPreamp: -6 dB\nFilter: ON PK Fc 100 Hz Gain 3 dB")
                .unwrap()
                .is_flat()
        );
        assert!(!parse("Bypass: OFF\nPreamp: -6 dB").unwrap().is_flat());
    }

    #[test]
    fn switched_off_is_the_original_about_as_loud() {
        let same = |text: &str, db: f64| {
            let original = parse(text).unwrap().original();
            assert!(original.filters.is_empty());
            assert!((original.preamp_db - db).abs() < 0.3, "{text}: {}", original.preamp_db);
        };
        same("", 0.0);
        same("Preamp: -4 dB", -4.0);
        // Everything from 20 Hz up raised by 3 dB is simply 3 dB louder.
        same("Preamp: -4 dB\nFilter: ON HSC Fc 10 Hz Gain 3 dB", -1.0);
        // One narrow bump hardly counts.
        same("Preamp: -6 dB\nFilter: ON PK Fc 1000 Hz Gain 6 dB Q 20", -5.9);
    }

    #[test]
    fn mistakes_name_their_line() {
        for (text, line) in [
            ("Preamp: loud", "line 1"),
            ("\nFilter: ON PK Gain 3 dB", "line 2"),
            ("Filter: ON XX Fc 100 Hz", "line 1"),
            ("Filter: ON PK Fc 100 Hz Gain 300 dB", "line 1"),
            ("Filter: PK Fc 100 Hz", "line 1"),
            ("hello", "line 1"),
            ("Volume: 3", "line 1"),
        ] {
            assert!(parse(text).unwrap_err().starts_with(line), "{text}");
        }
    }

    #[test]
    fn every_setting_stays_steady() {
        // The far corners: a filter that blows up would be very loud.
        for hz in [10, 20_000] {
            for db in [-30, 30] {
                for kind in ["PK", "LSC", "HSC", "LPQ", "HPQ"] {
                    let text = format!("Preamp: 0 dB\nFilter: ON {kind} Fc {hz} Hz Gain {db} dB Q 0.05");
                    let out = response(&text, 440.0);
                    assert!(out.is_finite() && out < 40.0, "{text}: {out}");
                }
            }
        }
    }

    /// Stands in for YouTube's sound: a 50 Hz tone.
    struct Tone(CodecParameters, AudioBuffer<f32>, u64);

    impl Tone {
        fn boxed() -> Box<dyn Decoder> {
            use symphonia::core::audio::{Channels, SignalSpec};
            let spec = SignalSpec::new(48_000, Channels::FRONT_LEFT | Channels::FRONT_RIGHT);
            Box::new(Self(CodecParameters::default(), AudioBuffer::new(960, spec), 0))
        }
    }

    impl Decoder for Tone {
        fn try_new(_: &CodecParameters, _: &DecoderOptions) -> DecodeResult<Self> {
            unsupported_error("made by hand")
        }
        fn supported_codecs() -> &'static [CodecDescriptor] {
            &[]
        }
        fn reset(&mut self) {}
        fn codec_params(&self) -> &CodecParameters {
            &self.0
        }
        fn decode(&mut self, _: &Packet) -> DecodeResult<AudioBufferRef<'_>> {
            let start = self.2;
            self.2 += 960;
            self.1.clear();
            self.1.render_reserved(Some(960));
            for channel in 0..2 {
                for (i, sample) in self.1.chan_mut(channel).iter_mut().enumerate() {
                    *sample = (TAU * 50.0 * (start + i as u64) as f64 / 48_000.0).sin() as f32;
                }
            }
            Ok(self.1.as_audio_buffer_ref())
        }
        fn finalize(&mut self) -> FinalizeResult {
            FinalizeResult::default()
        }
        fn last_decoded(&self) -> AudioBufferRef<'_> {
            self.1.as_audio_buffer_ref()
        }
    }

    /// The loudness (dB) of the tone after a second.
    fn bass(decoder: &mut Tuned) -> f64 {
        let packet = Packet::new_from_slice(0, 0, 960, &[]);
        for _ in 0..50 {
            decoder.decode(&packet).unwrap();
        }
        let AudioBufferRef::F32(out) = decoder.last_decoded() else {
            panic!("not f32")
        };
        assert_eq!(out.frames(), 960);
        10.0 * (out.chan(1).iter().map(|x| f64::from(*x).powi(2)).sum::<f64>() / 960.0).log10()
    }

    #[test]
    fn a_preset_is_heard_at_once_and_only_in_its_server() {
        let (here, there) = (Sound::new(Preset::None), Sound::new(Preset::None));
        let mut playing = Tuned::new(Tone::boxed(), here.clone(), 0.0);
        let mut elsewhere = Tuned::new(Tone::boxed(), there, 0.0);
        let (none, other) = (bass(&mut playing), bass(&mut elsewhere));
        here.set(Preset::Tuned);
        let tuned = bass(&mut playing);
        here.set(Preset::Phonk);
        let phonk = bass(&mut playing);
        assert!(tuned > none + 1.0 && phonk > tuned + 8.0, "{none} {tuned} {phonk}");
        assert!((bass(&mut elsewhere) - other).abs() < 0.1);
    }

    #[test]
    fn a_song_keeps_its_own_gain_when_the_preset_changes() {
        let sound = Sound::new(Preset::Tuned);
        let mut usual = Tuned::new(Tone::boxed(), sound.clone(), 0.0);
        let mut louder = Tuned::new(Tone::boxed(), sound.clone(), 6.0);
        for preset in [Preset::Tuned, Preset::None, Preset::Phonk] {
            sound.set(preset);
            let more = bass(&mut louder) - bass(&mut usual);
            assert!((more - 6.0).abs() < 0.1, "{preset:?}: {more}");
        }
    }

    #[test]
    fn presets_go_by_name_and_phonk_stays_hidden() {
        for preset in Preset::ALL {
            assert_eq!(Preset::from_name(preset.name()), Some(preset));
            assert_eq!(Sound::new(preset).get(), preset);
        }
        assert_eq!(Preset::from_name(" PHONK "), Some(Preset::Phonk));
        assert_eq!(Preset::from_name("loud"), None);
        assert_eq!(Preset::default(), Preset::Tuned);
        assert!(!Preset::suggested().contains(&"phonk"));
    }
}
