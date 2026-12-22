//! What time it is somewhere (#90): `/time Morocco` and "@bot what time is it in Morocco?".
//!
//! Models get time-zone sums wrong, so the AI never does them. Like `IMAGE:` and `PLAY:`, it names the place's time
//! zone on a hidden line and puts `[TIME]` where the time goes; the bot works the time out (`chrono-tz`: the IANA
//! database, daylight saving included) and fills it in. One request, in her voice.

use chrono::{DateTime, FixedOffset, Utc};
use chrono_tz::{TZ_VARIANTS, Tz};

const MARK: &str = "TIME:";
/// Where the AI puts the time.
pub const SLOT: &str = "[TIME]";
/// Where the bot's people are, for "what time is it?" with no place.
pub const HOME: &str = "America/Vancouver";

/// Added to the AI's instructions. Check a change with `real_time_questions` below.
pub const INSTRUCTIONS: &str = "

THE TIME SOMEWHERE:

You can tell people what time it is anywhere. When the last message asks what time it is somewhere (a city, a country, a
time zone), write your reply with [TIME] where the time goes, then a line starting with TIME: and that place's time zone
as an IANA name, nothing else on it. The bot puts the real time in: never write a time yourself.

Someone says: what time is it in Morocco?
You write:
<your reply, one short sentence with [TIME] in it>
TIME: Africa/Casablanca

Someone says: whats the time in tokyo and new york
You write:
<your reply, one or two short sentences with [TIME] in it twice, Tokyo's first>
TIME: Asia/Tokyo
TIME: America/New_York

Someone says: what time is it in UTC+5
You write:
<your reply, one short sentence with [TIME] in it>
TIME: UTC+5

- One TIME: line per place, in the same order as their [TIME]. A country with several zones: its capital's.
- An offset or UTC itself: write UTC, UTC+5 or UTC-3:30.
- No place named (\"what time is it?\"): it's for here, America/Vancouver.
- Only when they ask what time it is. Talking about time zones, or how long ago something was, needs no line.
- A place you don't know: say so, without a line.";

/// A time zone: a named one, with its daylight saving, or a fixed offset from UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Named(Tz),
    Offset(FixedOffset),
}

/// Common abbreviations, read as the place they usually mean (EST as New York, daylight saving and all).
const ABBREVIATIONS: &[(&str, &str)] = &[
    ("PST", "America/Los_Angeles"),
    ("PDT", "America/Los_Angeles"),
    ("PT", "America/Los_Angeles"),
    ("MST", "America/Denver"),
    ("MDT", "America/Denver"),
    ("MT", "America/Denver"),
    ("CST", "America/Chicago"),
    ("CDT", "America/Chicago"),
    ("CT", "America/Chicago"),
    ("EST", "America/New_York"),
    ("EDT", "America/New_York"),
    ("ET", "America/New_York"),
    ("BST", "Europe/London"),
    ("CET", "Europe/Paris"),
    ("CEST", "Europe/Paris"),
    ("JST", "Asia/Tokyo"),
    ("KST", "Asia/Seoul"),
    ("IST", "Asia/Kolkata"),
    ("AEST", "Australia/Sydney"),
    ("AEDT", "Australia/Sydney"),
];

/// Reads a time zone: an IANA name (any case), a city in one (`tokyo`, `new york`), a common abbreviation (`PST`),
/// or an offset (`UTC`, `UTC+5`, `GMT-3:30`). Countries and other cities need the AI.
pub fn zone(text: &str) -> Option<Zone> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Some(offset) = offset(text) {
        return Some(Zone::Offset(offset));
    }
    let named = |name: &str| {
        TZ_VARIANTS
            .iter()
            .copied()
            .find(|tz| tz.name().eq_ignore_ascii_case(name))
    };
    if let Some((_, name)) = ABBREVIATIONS.iter().find(|(abbr, _)| abbr.eq_ignore_ascii_case(text)) {
        return named(name).map(Zone::Named);
    }
    let city = text.replace(' ', "_");
    named(&city)
        .or_else(|| {
            TZ_VARIANTS.iter().copied().find(|tz| {
                tz.name()
                    .rsplit('/')
                    .next()
                    .is_some_and(|last| last.eq_ignore_ascii_case(&city))
            })
        })
        .map(Zone::Named)
}

/// `UTC`, `GMT`, `UTC+5`, `UTC-3:30`, `GMT+05:45`.
fn offset(text: &str) -> Option<FixedOffset> {
    let upper = text.to_ascii_uppercase();
    let rest = upper.strip_prefix("UTC").or_else(|| upper.strip_prefix("GMT"))?.trim();
    if rest.is_empty() {
        return FixedOffset::east_opt(0);
    }
    let first = rest.chars().next()?;
    let sign = match first {
        '+' => 1,
        '-' | '−' => -1,
        _ => return None,
    };
    let body = rest[first.len_utf8()..].trim();
    let (hours, minutes) = body.split_once(':').unwrap_or((body, "0"));
    let (hours, minutes): (i32, i32) = (hours.trim().parse().ok()?, minutes.trim().parse().ok()?);
    if !(0..=14).contains(&hours) || !(0..60).contains(&minutes) {
        return None;
    }
    FixedOffset::east_opt(sign * (hours * 3600 + minutes * 60))
}

/// The time in `zone`, like "3:42 PM on Tuesday".
pub fn clock(zone: Zone, now: DateTime<Utc>) -> String {
    const FORMAT: &str = "%-I:%M %p on %A";
    match zone {
        Zone::Named(tz) => now.with_timezone(&tz).format(FORMAT).to_string(),
        Zone::Offset(offset) => now.with_timezone(&offset).format(FORMAT).to_string(),
    }
}

/// The AI's answer with the times filled in and its `TIME:` lines gone. Each `[TIME]` gets the next line's time, in
/// order; a time with no `[TIME]` for it is added at the end, so it's never lost. An answer without the lines is left
/// alone.
pub fn fill(answer: &str, now: DateTime<Utc>) -> String {
    let mut zones = Vec::new();
    let mut seen = Vec::new();
    for line in answer.lines() {
        // Models like to dress lines up: bullets, bold, code.
        let bare = line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '-' | '•' | '>'));
        match bare.get(..MARK.len()) {
            Some(mark) if mark.eq_ignore_ascii_case(MARK) => {
                let name = bare[MARK.len()..].trim().trim_end_matches(['*', '`']).trim();
                zones.push((name.to_owned(), zone(name)));
            }
            _ => seen.push(line),
        }
    }
    if zones.is_empty() {
        return answer.to_owned();
    }
    seen.retain(|line| line.trim() != "```"); // left over when the lines were in a code block
    let mut text = seen.join("\n").trim().to_owned();
    let mut used = 0;
    while let Some(at) = text.find(SLOT) {
        let time = match zones.get(used) {
            Some((_, Some(zone))) => clock(*zone, now),
            _ => "(a time I couldn't work out)".to_owned(),
        };
        text.replace_range(at..at + SLOT.len(), &time);
        used += 1;
    }
    for (name, zone) in zones.iter().skip(used) {
        if let Some(zone) = zone {
            text.push_str(&format!("\n🕒 {name}: {}", clock(*zone, now)));
        }
    }
    text
}

/// A plain answer, for when the AI can't help: `None` if `place` isn't a zone `zone` can read.
pub fn plain(place: &str, now: DateTime<Utc>) -> Option<String> {
    let zone = zone(place)?;
    Some(format!("It's {} in {}.", clock(zone, now), place.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    /// A Tuesday, 20:00 UTC: winter in the north, summer in the south.
    const NOW: &str = "2026-12-22T20:00:00Z";

    fn named(name: &str) -> Option<Zone> {
        Some(Zone::Named(name.parse().unwrap()))
    }

    #[test]
    fn reads_zones_cities_abbreviations_and_offsets() {
        assert_eq!(zone("Africa/Casablanca"), named("Africa/Casablanca"));
        assert_eq!(zone("asia/tokyo"), named("Asia/Tokyo"));
        assert_eq!(zone("Tokyo"), named("Asia/Tokyo"));
        assert_eq!(zone("new york"), named("America/New_York"));
        assert_eq!(zone("  Vancouver "), named("America/Vancouver"));
        assert_eq!(zone("pst"), named("America/Los_Angeles"));
        assert_eq!(
            zone("EST"),
            named("America/New_York"),
            "EST means New York, not the fixed zone"
        );
        assert_eq!(zone("UTC"), Some(Zone::Offset(FixedOffset::east_opt(0).unwrap())));
        assert_eq!(
            zone("utc+5"),
            Some(Zone::Offset(FixedOffset::east_opt(5 * 3600).unwrap()))
        );
        assert_eq!(
            zone("GMT-3:30"),
            Some(Zone::Offset(FixedOffset::west_opt(3 * 3600 + 1800).unwrap()))
        );
        assert_eq!(
            zone("UTC +05:45"),
            Some(Zone::Offset(FixedOffset::east_opt(5 * 3600 + 45 * 60).unwrap()))
        );
        for not in [
            "", "Morocco", "Atlantis", "UTC+15", "UTC+5:60", "UTC5", "UTC+x", "Asia/",
        ] {
            assert_eq!(zone(not), None, "{not}");
        }
    }

    #[test]
    fn the_clock_follows_daylight_saving() {
        let now = utc(NOW);
        assert_eq!(clock(zone("Asia/Tokyo").unwrap(), now), "5:00 AM on Wednesday");
        assert_eq!(clock(zone("America/Vancouver").unwrap(), now), "12:00 PM on Tuesday");
        assert_eq!(
            clock(zone("Australia/Sydney").unwrap(), now),
            "7:00 AM on Wednesday",
            "summer time there"
        );
        assert_eq!(
            clock(zone("America/Vancouver").unwrap(), utc("2026-07-01T20:00:00Z")),
            "1:00 PM on Wednesday"
        );
        assert_eq!(clock(zone("UTC-3:30").unwrap(), now), "4:30 PM on Tuesday");
    }

    #[test]
    fn fills_each_slot_with_its_zones_time() {
        let now = utc(NOW);
        assert_eq!(
            fill("Ooh, it's [TIME] in Morocco~\nTIME: Africa/Casablanca", now),
            "Ooh, it's 9:00 PM on Tuesday in Morocco~"
        );
        assert_eq!(
            fill(
                "Tokyo: [TIME], New York: [TIME].\n**TIME: Asia/Tokyo**\n- TIME: America/New_York",
                now
            ),
            "Tokyo: 5:00 AM on Wednesday, New York: 3:00 PM on Tuesday."
        );
        assert_eq!(
            fill("```\nIt's [TIME].\ntime: utc\n```", now),
            "It's 8:00 PM on Tuesday."
        );
    }

    #[test]
    fn a_time_without_its_slot_is_added_and_a_bad_zone_is_owned_up_to() {
        let now = utc(NOW);
        assert_eq!(
            fill("Let me check the sundial!\nTIME: Asia/Tokyo", now),
            "Let me check the sundial!\n🕒 Asia/Tokyo: 5:00 AM on Wednesday"
        );
        assert_eq!(
            fill("It's [TIME] there.\nTIME: Mars/Olympus", now),
            "It's (a time I couldn't work out) there."
        );
        assert_eq!(
            fill("Hehe~ no idea where that is.", now),
            "Hehe~ no idea where that is."
        );
    }

    #[test]
    fn plain_answers_need_a_zone_it_can_read() {
        let now = utc(NOW);
        assert_eq!(plain(" Tokyo ", now).unwrap(), "It's 5:00 AM on Wednesday in Tokyo.");
        assert_eq!(plain("Morocco", now), None);
    }

    #[test]
    fn she_knows_how_in_servers() {
        assert!(crate::mentions::server_instructions().contains(INSTRUCTIONS));
    }

    #[test]
    fn home_is_a_real_zone() {
        assert_eq!(zone(HOME), named("America/Vancouver"));
        assert!(INSTRUCTIONS.contains(HOME));
    }

    /// The real Gemini, by hand: `cargo test real_time_questions -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_time_questions() {
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = crate::ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let system = crate::mentions::server_instructions();
        let mut wrong = Vec::new();
        for (text, want) in [
            ("what time is it in Morocco?", Some("Africa/Casablanca")),
            ("whats the time in tokyo", Some("Asia/Tokyo")),
            ("what time is it rn in london and sydney", Some("Europe/London")),
            ("time in PST?", Some("America/Los_Angeles")),
            ("what time is it?", Some("America/Vancouver")),
            ("what's your favourite time of day?", None),
            ("play some songs by daft punk", None),
        ] {
            let prompt = format!("Sam says to you: {text}");
            let answer = crate::ai::patiently(&gemini, &system, &prompt).await;
            let lines: Vec<&str> = answer.lines().filter(|l| l.contains(MARK)).collect();
            let right = match want {
                Some(zone) => lines.iter().any(|l| l.contains(zone)) && answer.contains(SLOT),
                None => lines.is_empty(),
            };
            println!(
                "{} {text}\n    {}\n    -> {}",
                if right { "ok   " } else { "WRONG" },
                answer.replace('\n', " / "),
                fill(&answer, Utc::now()).replace('\n', " / ")
            );
            if !right {
                wrong.push(text);
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
