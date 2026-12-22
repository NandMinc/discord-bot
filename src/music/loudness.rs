//! Making songs about equally loud (#85). YouTube's sound is as loud as whoever uploaded it made it, so before a song
//! plays, a few short pieces from all over it are measured, and the whole song gets one steady gain (`eq.rs` applies it).
//! Quiet and loud parts within a song stay as they are, and nothing pumps.
//!
//! Loudness is measured like broadcasters and streaming services do (ITU-R BS.1770): what the ear hears best counts most,
//! and near-silence doesn't count. Its unit is LUFS; one more is one dB louder.

use std::f64::consts::TAU;
use std::io::Cursor;
use std::time::Duration;

use songbird::input::{AudioStream, Input, LiveInput};
use symphonia::core::audio::{AudioBuffer, Signal};
use symphonia::core::io::ReadOnlySource;

use super::lookup::Audio;
use super::{player, position};

/// A song this loud plays at exactly the level `eq.txt` sets: about the middle of a dozen songs
/// of all kinds, which went from -14 to -5 (and a quiet piano piece at -29).
const NORMAL: f64 = -11.0;
/// The most a song is turned up or down, in dB.
const MOST: f64 = 12.0;
/// How many pieces of a song are measured, and how long each is at least.
const PIECES: u32 = 5;
const PIECE: Duration = Duration::from_secs(8);
/// Measuring longer than this isn't worth the wait: the song plays as it comes.
const PATIENCE: Duration = Duration::from_secs(4);

/// How much to turn a song up (or down, below 0), in dB. 0 if it can't be measured.
pub async fn gain(client: &reqwest::Client, audio: &Audio) -> f64 {
    match tokio::time::timeout(PATIENCE, measure(client, audio)).await {
        Ok(Ok(loudness)) => {
            let gain = towards_normal(loudness);
            println!("music: loudness {loudness:.1} LUFS, so {gain:+.1} dB");
            gain
        }
        Ok(Err(why)) => {
            eprintln!("music: couldn't measure the loudness: {why}");
            0.0
        }
        Err(_) => {
            eprintln!("music: measuring the loudness took too long");
            0.0
        }
    }
}

fn towards_normal(loudness: f64) -> f64 {
    (NORMAL - loudness).clamp(-MOST, MOST)
}

async fn measure(client: &reqwest::Client, audio: &Audio) -> Result<f64, String> {
    let pieces = position::pieces(client, &audio.url, &player::headers(audio), PIECES, PIECE).await?;
    let mut inputs = Vec::new();
    for piece in pieces {
        let raw = LiveInput::Raw(AudioStream {
            input: Box::new(ReadOnlySource::new(Cursor::new(piece))),
        });
        let codecs = songbird::input::codecs::get_codec_registry();
        let probe = songbird::input::codecs::get_probe();
        let input = Input::Live(raw, None).make_playable_async(codecs, probe).await;
        inputs.push(input.map_err(|e| e.to_string())?);
    }
    // Decoding is real work: not on the threads that keep the bot responsive.
    let blocks = tokio::task::spawn_blocking(move || inputs.into_iter().flat_map(decode).collect::<Vec<_>>());
    loudness(&blocks.await.map_err(|e| e.to_string())?).ok_or_else(|| "it's silent".to_owned())
}

/// The powers of a piece's blocks. A piece is cut out of the file, so it ends in an error: that's only the end.
fn decode(mut input: Input) -> Vec<f64> {
    let Some(parsed) = input.parsed_mut() else {
        return Vec::new();
    };
    let mut meter: Option<Meter> = None;
    let mut sound = AudioBuffer::<f32>::unused();
    while let Ok(packet) = parsed.format.next_packet() {
        if packet.track_id() != parsed.track_id {
            continue;
        }
        let Ok(decoded) = parsed.decoder.decode(&packet) else {
            break;
        };
        let spec = *decoded.spec();
        if sound.capacity() < decoded.capacity() || *sound.spec() != spec {
            sound = decoded.make_equivalent();
        }
        decoded.convert(&mut sound);
        let channels = spec.channels.count();
        let meter = meter.get_or_insert_with(|| Meter::new(spec.rate, channels));
        let planes: Vec<&[f32]> = (0..channels.min(meter.channels.len())).map(|c| sound.chan(c)).collect();
        meter.hear(&planes);
    }
    meter.map(|m| m.blocks()).unwrap_or_default()
}

/// One of the two filters that make a meter hear like an ear.
#[derive(Clone, Copy)]
struct Filter {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Filter {
    /// The head: high tones reach the ear about 4 dB louder.
    fn head(rate: f64) -> Self {
        let k = (TAU * 1_681.974_45 / rate / 2.0).tan();
        let (q, high) = (0.707_175_24, 10f64.powf(3.999_843_85 / 20.0));
        let middle = high.powf(0.499_666_77);
        let a0 = 1.0 + k / q + k * k;
        Self {
            b: [
                (high + middle * k / q + k * k) / a0,
                2.0 * (k * k - high) / a0,
                (high - middle * k / q + k * k) / a0,
            ],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            z: [0.0; 2],
        }
    }

    /// The deepest bass is felt more than heard.
    fn rumble(rate: f64) -> Self {
        let k = (TAU * 38.135_47 / rate / 2.0).tan();
        let q = 0.500_327_04;
        let a0 = 1.0 + k / q + k * k;
        Self {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            z: [0.0; 2],
        }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// Measures sound as it comes in.
struct Meter {
    channels: Vec<[Filter; 2]>,
    /// The power of each finished tenth of a second.
    tenths: Vec<f64>,
    /// The tenth being filled: its energy, and how many moments of sound it has.
    energy: f64,
    filled: usize,
    tenth: usize,
}

impl Meter {
    fn new(rate: u32, channels: usize) -> Self {
        let hz = f64::from(rate);
        Self {
            channels: vec![[Filter::head(hz), Filter::rumble(hz)]; channels],
            tenths: Vec::new(),
            energy: 0.0,
            filled: 0,
            tenth: (rate as usize / 10).max(1),
        }
    }

    /// `sound`: the samples of each channel.
    fn hear(&mut self, sound: &[&[f32]]) {
        for at in 0..sound.iter().map(|c| c.len()).min().unwrap_or(0) {
            for (channel, filters) in sound.iter().zip(&mut self.channels) {
                let heard = filters.iter_mut().fold(f64::from(channel[at]), |x, f| f.run(x));
                self.energy += heard * heard;
            }
            self.filled += 1;
            if self.filled == self.tenth {
                self.tenths.push(self.energy / self.tenth as f64);
                (self.energy, self.filled) = (0.0, 0);
            }
        }
    }

    /// The powers of blocks of 0.4 s, one starting every 0.1 s.
    fn blocks(&self) -> Vec<f64> {
        self.tenths.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect()
    }
}

fn lufs(power: f64) -> f64 {
    -0.691 + 10.0 * power.log10()
}

/// The loudness of all blocks together, leaving out silence and whatever is far quieter than the rest.
fn loudness(blocks: &[f64]) -> Option<f64> {
    let average = |least: f64| {
        let loud = blocks.iter().filter(|p| lufs(**p) > least);
        let (sum, count) = loud.fold((0.0, 0u32), |(sum, n), p| (sum + p, n + 1));
        (count > 0).then(|| lufs(sum / f64::from(count)))
    };
    average(average(-70.0)? - 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn tone(hz: f64, size: f64, seconds: u32) -> Vec<f32> {
        let at = |i: u32| (size * (TAU * hz * f64::from(i) / f64::from(RATE)).sin()) as f32;
        (0..RATE * seconds).map(at).collect()
    }

    fn heard(sound: &[&[f32]]) -> Option<f64> {
        let mut meter = Meter::new(RATE, sound.len());
        meter.hear(sound);
        loudness(&meter.blocks())
    }

    fn near(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() < 0.1)
    }

    /// The standard's own check: a full 997 Hz tone in one channel is -3.01, and in both 3 more.
    #[test]
    fn agrees_with_the_standard() {
        let full = tone(997.0, 1.0, 3);
        assert!(near(heard(&[&full]), -3.01), "{:?}", heard(&[&full]));
        assert!(near(heard(&[&full, &full]), 0.0));
        let tenth = tone(997.0, 0.1, 3);
        assert!(near(heard(&[&tenth, &tenth]), -20.0));
    }

    #[test]
    fn hears_like_an_ear() {
        let level = |hz| heard(&[&tone(hz, 0.5, 3)]).unwrap();
        assert!(level(30.0) < level(1000.0) - 3.0, "deep bass counts less");
        assert!(level(6000.0) > level(1000.0) + 2.0, "high tones count more");
    }

    #[test]
    fn quiet_parts_dont_make_a_song_quieter() {
        let loud = tone(997.0, 0.5, 5);
        let alone = heard(&[&loud]).unwrap();
        for quiet in [0.0, 0.01] {
            let with_pause = [loud.clone(), tone(997.0, quiet, 10)].concat();
            assert!((heard(&[&with_pause]).unwrap() - alone).abs() < 0.3, "{quiet}");
        }
        assert_eq!(heard(&[&tone(997.0, 0.0, 2)]), None, "silence has no loudness");
        assert_eq!(heard(&[]), None);
    }

    #[test]
    fn loud_songs_go_down_and_quiet_ones_up_within_limits() {
        assert_eq!(towards_normal(NORMAL), 0.0);
        assert_eq!(towards_normal(NORMAL + 3.0), -3.0);
        assert_eq!(towards_normal(NORMAL - 5.0), 5.0);
        assert_eq!(towards_normal(-60.0), MOST);
        assert_eq!(towards_normal(20.0), -MOST);
    }

    /// Real songs, by hand: `YTDLP="..." cargo test real_loudness -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "talks to YouTube"]
    async fn real_loudness_of_songs() {
        let program = std::env::var("YTDLP").unwrap_or_else(|_| "yt-dlp".into());
        let lookup = crate::music::lookup::Lookup::new(program.split_whitespace().map(str::to_owned).collect());
        let client = reqwest::Client::new();
        let check = async |title: &str| {
            let found = lookup.find(&crate::music::parse_wish(title).unwrap()).await.unwrap();
            let audio = lookup.audio(&found.songs[0]).await.unwrap();
            let began = std::time::Instant::now();
            let got = measure(&client, &audio).await;
            println!("{got:.1?} in {:.1?}: {}", began.elapsed(), found.songs[0].label());
            got.unwrap()
        };
        let mut all: Vec<f64> = Vec::new();
        for pair in [
            ["Polyphia - Playing God", "Daft Punk - One More Time"],
            ["Queen - Bohemian Rhapsody", "Billy Paul - Me and Mrs Jones"],
            ["Metallica - Enter Sandman", "Laufey - From the Start"],
            ["Kendrick Lamar - HUMBLE.", "Fleetwood Mac - Dreams"],
            ["YOASOBI - Idol", "Debussy - Clair de Lune"],
            ["Skrillex - Bangarang", "Billie Eilish - when the party's over"],
        ] {
            let (a, b) = tokio::join!(check(pair[0]), check(pair[1]));
            all.extend([a, b]);
        }
        all.sort_by(f64::total_cmp);
        println!("{all:.1?}");
    }
}
