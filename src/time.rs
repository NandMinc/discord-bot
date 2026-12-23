//! What time it is somewhere (#90): `/time Morocco` and "@bot what time is it in Morocco?".
//!
//! Models get time-zone sums wrong, so the AI never does them. Like `IMAGE:` and `PLAY:`, it names the place's time
//! zone on a hidden line and puts `[TIME]` where the time goes; the bot works the time out (the IANA database,
//! daylight saving included, built in by `jiff`) and fills it in. One request, in her voice.
//!
//! The database must be new enough: BC and Alberta stopped changing their clocks in 2026 (tzdata 2026c). `chrono-tz`
//! still bundled 2025b, an hour off there all winter (#94); `alberta_and_bc_kept_summer_time` checks it.
//!
//! Each person can save their own zone (`/timezone`, #92): "what time is it?" is for that zone, Vancouver otherwise.
//! A time something happens ("league at 6pm") goes on an `AT:` line and becomes a Discord timestamp, which Discord
//! shows in each reader's own zone.

use std::sync::LazyLock;

use chrono::{
    DateTime, Datelike, Duration, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc, Weekday,
};
use rusqlite::{Connection, OptionalExtension};

/// Every zone name in the database, like `America/Edmonton`.
static NAMES: LazyLock<Vec<String>> = LazyLock::new(|| {
    jiff::tz::db()
        .available()
        .map(|name| name.as_str().to_owned())
        .collect()
});

const MARK: &str = "TIME:";
/// Where the AI puts the time.
pub const SLOT: &str = "[TIME]";
/// What the AI names for "what time is it?" with no place: the asker's own zone.
pub const HERE: &str = "here";
const AT_MARK: &str = "AT:";
/// Where the AI puts a time something happens.
pub const AT_SLOT: &str = "[AT]";
/// Where the bot's people are: the zone of anyone who hasn't saved their own.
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
- No place named (\"what time is it?\"): write TIME: here. The bot knows their time zone.
- Only when they ask what time it is. Talking about time zones, or how long ago something was, needs no line.
- A place you don't know: say so, without a line.

WHEN SOMETHING HAPPENS:

When you tell people the clock time something happens (they ask you to announce a game at 6pm, or say when to meet),
write [AT] where the time goes, then a line starting with AT: and the time as 24-hour HH:MM. Put the day before it if
one was said (today, tomorrow, a weekday or a date as YYYY-MM-DD) and a time zone after it if one was named. The bot
shows the time to each reader in their own time zone, so you can say \"your time\".

Someone says: tell everyone league 10 mans at 6pm
You write:
<your reply, one or two short sentences announcing it, with [AT] in it>
AT: 18:00

Someone says: let the server know we raid friday at 8:30pm eastern
You write:
<your reply, one or two short sentences announcing it, with [AT] in it>
AT: friday 20:30 America/New_York

- Every [AT] needs its AT: line, with the day and the time zone if they were said.
- No time zone named: it's the speaker's own, so write none.
- Only for a clock time. \"In two hours\" or \"tonight\" without one needs no line.";

/// A time zone: a named one, with its daylight saving, or a fixed offset from UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    /// A name in the database, as it's spelt there.
    Named(&'static str),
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
    let named = |name: &str| NAMES.iter().find(|known| known.eq_ignore_ascii_case(name));
    if let Some((_, name)) = ABBREVIATIONS.iter().find(|(abbr, _)| abbr.eq_ignore_ascii_case(text)) {
        return named(name).map(|name| Zone::Named(name));
    }
    let city = text.replace(' ', "_");
    named(&city)
        .or_else(|| {
            NAMES.iter().find(|known| {
                known
                    .rsplit('/')
                    .next()
                    .is_some_and(|last| last.eq_ignore_ascii_case(&city))
            })
        })
        .map(|name| Zone::Named(name))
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

impl Zone {
    /// How it's saved and shown: the IANA name, or `UTC+5:30`. [`zone`] reads it back.
    pub fn label(self) -> String {
        match self {
            Self::Named(name) => name.to_owned(),
            Self::Offset(offset) => {
                let seconds = offset.local_minus_utc();
                let (hours, minutes) = (seconds.abs() / 3600, seconds.abs() % 3600 / 60);
                let sign = if seconds < 0 { '-' } else { '+' };
                match (hours, minutes) {
                    (0, 0) => "UTC".to_owned(),
                    (_, 0) => format!("UTC{sign}{hours}"),
                    _ => format!("UTC{sign}{hours}:{minutes:02}"),
                }
            }
        }
    }

    /// Its offset from UTC at `at`.
    fn offset_at(self, at: DateTime<Utc>) -> FixedOffset {
        let utc = FixedOffset::east_opt(0).expect("UTC");
        match self {
            Self::Named(name) => {
                let (Ok(tz), Ok(at)) = (jiff::tz::db().get(name), jiff::Timestamp::from_second(at.timestamp())) else {
                    return utc;
                };
                FixedOffset::east_opt(tz.to_offset(at).seconds()).unwrap_or(utc)
            }
            Self::Offset(offset) => offset,
        }
    }

    /// When the clock here shows `at`: the earlier one when it shows it twice, and just after a skipped hour.
    fn local(self, at: NaiveDateTime) -> Option<DateTime<Utc>> {
        match self {
            Self::Named(name) => {
                let tz = jiff::tz::db().get(name).ok()?;
                let civil = jiff::civil::DateTime::new(
                    i16::try_from(at.year()).ok()?,
                    i8::try_from(at.month()).ok()?,
                    i8::try_from(at.day()).ok()?,
                    i8::try_from(at.hour()).ok()?,
                    i8::try_from(at.minute()).ok()?,
                    0,
                    0,
                )
                .ok()?;
                let when = tz.to_ambiguous_timestamp(civil).compatible().ok()?;
                DateTime::from_timestamp(when.as_second(), 0)
            }
            Self::Offset(offset) => offset.from_local_datetime(&at).earliest().map(|t| t.to_utc()),
        }
    }

    fn date(self, now: DateTime<Utc>) -> NaiveDate {
        now.with_timezone(&self.offset_at(now)).date_naive()
    }
}

/// The zone of anyone who hasn't saved their own.
pub fn home() -> Zone {
    zone(HOME).expect("HOME is a zone")
}

/// The time in `zone`, like "3:42 PM on Tuesday".
pub fn clock(zone: Zone, now: DateTime<Utc>) -> String {
    const FORMAT: &str = "%-I:%M %p on %A";
    now.with_timezone(&zone.offset_at(now)).format(FORMAT).to_string()
}

/// A Discord timestamp: shown to each reader in their own zone. `style` is Discord's letter (`t`: 6:00 PM).
pub fn stamp(at: DateTime<Utc>, style: char) -> String {
    format!("<t:{}:{style}>", at.timestamp())
}

/// The text after `mark` if `line` is one of the AI's hidden lines. Models like to dress lines up: bullets, bold, code.
fn hidden<'a>(line: &'a str, mark: &str) -> Option<&'a str> {
    let bare = line.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '`' | '-' | '•' | '>'));
    let found = bare.get(..mark.len())?;
    found
        .eq_ignore_ascii_case(mark)
        .then(|| bare[mark.len()..].trim().trim_end_matches(['*', '`']).trim())
}

/// When an `AT:` line means, read in `home` unless it names a zone: `18:00`, `friday 20:30 America/New_York`,
/// `tomorrow 6:30pm`, `2026-12-31 23:00 UTC`. With no day it's the next time the clock shows it.
pub fn moment(text: &str, now: DateTime<Utc>, home: Zone) -> Option<DateTime<Utc>> {
    let words: Vec<&str> = text.split_whitespace().collect();
    // The time, with "pm" maybe a word of its own.
    let (at, time, taken) = words.iter().enumerate().find_map(|(i, word)| {
        let next = words.get(i + 1).copied().unwrap_or("");
        let half = matches!(next.to_ascii_lowercase().as_str(), "am" | "pm");
        clock_time(&if half {
            format!("{word}{next}")
        } else {
            (*word).to_owned()
        })
        .map(|time| (i, time, if half { 2 } else { 1 }))
    })?;
    let zone = match words[at + taken..].join(" ") {
        rest if rest.is_empty() => home,
        rest => self::zone(&rest)?,
    };
    let today = zone.date(now);
    let day: Vec<&str> = words[..at]
        .iter()
        .copied()
        .filter(|word| !matches!(word.to_ascii_lowercase().as_str(), "at" | "on"))
        .collect();
    let date = match day[..] {
        [] => {
            let date = today;
            match zone.local(date.and_time(time)) {
                Some(when) if when < now => today.succ_opt()?,
                _ => date,
            }
        }
        [day] => match day.to_ascii_lowercase().as_str() {
            "today" | "tonight" => today,
            "tomorrow" => today.succ_opt()?,
            day => match (day.parse::<Weekday>(), NaiveDate::parse_from_str(day, "%Y-%m-%d")) {
                (Ok(weekday), _) => {
                    let ahead = (7 + weekday.num_days_from_monday() - today.weekday().num_days_from_monday()) % 7;
                    let date = today + Duration::days(ahead.into());
                    match zone.local(date.and_time(time)) {
                        Some(when) if when < now => date + Duration::days(7),
                        _ => date,
                    }
                }
                (_, Ok(date)) => date,
                _ => return None,
            },
        },
        _ => return None,
    };
    zone.local(date.and_time(time))
}

/// `18:00`, `6:30`, `6pm`, `6:30PM`.
fn clock_time(word: &str) -> Option<NaiveTime> {
    let lower = word.to_ascii_lowercase();
    let (body, half) = match (lower.strip_suffix("am"), lower.strip_suffix("pm")) {
        (Some(body), _) => (body, Some(0)),
        (_, Some(body)) => (body, Some(12)),
        _ => (lower.as_str(), None),
    };
    let (hours, minutes) = match body.split_once(':') {
        Some((h, m)) if m.len() == 2 => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None if half.is_some() => (body.parse::<u32>().ok()?, 0),
        _ => return None,
    };
    let hours = match half {
        Some(_) if !(1..=12).contains(&hours) => return None,
        Some(add) => hours % 12 + add,
        None => hours,
    };
    NaiveTime::from_hms_opt(hours, minutes, 0)
}

/// How a time something happens is shown: Discord's timestamp, the day too if it isn't today, and how long until.
fn event(at: DateTime<Utc>, now: DateTime<Utc>, home: Zone) -> String {
    let style = if home.date(at) == home.date(now) { 't' } else { 'f' };
    format!("{} ({})", stamp(at, style), stamp(at, 'R'))
}

/// The AI's answer with the times filled in and its hidden lines gone. Each `[TIME]` gets the next `TIME:` line's
/// time, in order, and each `[AT]` the next `AT:` line's; `here` and times with no zone are the asker's `home`. A
/// time with no slot for it is added at the end, so it's never lost. Another place's time comes with the reader's
/// own, as a Discord timestamp. An answer without the lines is left alone.
pub fn fill(answer: &str, now: DateTime<Utc>, home: Zone) -> String {
    let mut zones = Vec::new();
    let mut moments = Vec::new();
    let mut seen = Vec::new();
    for line in answer.lines() {
        if let Some(name) = hidden(line, MARK) {
            let zone = if name.eq_ignore_ascii_case(HERE) {
                Some(home)
            } else {
                zone(name)
            };
            let name = if name.eq_ignore_ascii_case(HERE) {
                home.label()
            } else {
                name.to_owned()
            };
            zones.push((name, zone));
        } else if let Some(when) = hidden(line, AT_MARK) {
            moments.push(moment(when, now, home));
        } else {
            seen.push(line);
        }
    }
    if zones.is_empty() && moments.is_empty() && !answer.contains(SLOT) && !answer.contains(AT_SLOT) {
        return answer.to_owned();
    }
    seen.retain(|line| line.trim() != "```"); // left over when the lines were in a code block
    let mut text = seen.join("\n").trim().to_owned();
    const UNKNOWN: &str = "(a time I couldn't work out)";
    let mut used = 0;
    while let Some(at) = text.find(SLOT) {
        let time = match zones.get(used) {
            Some((_, Some(zone))) => clock(*zone, now),
            _ => UNKNOWN.to_owned(),
        };
        text.replace_range(at..at + SLOT.len(), &time);
        used += 1;
    }
    for (name, zone) in zones.iter().skip(used) {
        if let Some(zone) = zone {
            text.push_str(&format!("\n🕒 {name}: {}", clock(*zone, now)));
        }
    }
    let mut used = 0;
    while let Some(at) = text.find(AT_SLOT) {
        let time = match moments.get(used) {
            Some(Some(when)) => event(*when, now, home),
            _ => UNKNOWN.to_owned(),
        };
        text.replace_range(at..at + AT_SLOT.len(), &time);
        used += 1;
    }
    for when in moments.iter().skip(used).flatten() {
        text.push_str(&format!("\n🕒 {}", event(*when, now, home)));
    }
    if zones.iter().any(|(_, zone)| zone.is_some_and(|zone| zone != home)) {
        text.push_str(&format!("\n-# Your time: {}", stamp(now, 't')));
    }
    text
}

/// The first zone the AI's `TIME:` lines name, for `/timezone Calgary` (`here` isn't one).
pub fn named(answer: &str) -> Option<Zone> {
    answer.lines().filter_map(|line| hidden(line, MARK)).find_map(zone)
}

/// Saved zones, one per person, in every server (#92).
pub const MIGRATION: &str = "CREATE TABLE time_zones (user_id INTEGER PRIMARY KEY, zone TEXT NOT NULL);";

/// The zone `user` saved, if they did and it still reads.
pub fn saved(conn: &mut Connection, user: u64) -> rusqlite::Result<Option<Zone>> {
    let label: Option<String> = conn
        .query_row("SELECT zone FROM time_zones WHERE user_id = ?1", [user as i64], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(label.as_deref().and_then(zone))
}

/// Saves `user`'s zone, in place of any before.
pub fn save(conn: &mut Connection, user: u64, zone: Zone) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO time_zones (user_id, zone) VALUES (?1, ?2)
         ON CONFLICT (user_id) DO UPDATE SET zone = excluded.zone",
        rusqlite::params![user as i64, zone.label()],
    )?;
    Ok(())
}

/// `user`'s zone: the one they saved, or home. If the database fails it's home.
pub async fn zone_of(db: &crate::db::Db, user: u64) -> Zone {
    match db.call(move |c| saved(c, user)).await {
        Ok(zone) => zone.unwrap_or_else(home),
        Err(e) => {
            eprintln!("time zone: {e}");
            home()
        }
    }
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
        Some(Zone::Named(NAMES.iter().find(|known| *known == name).unwrap()))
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
        assert_eq!(clock(zone("America/New_York").unwrap(), now), "3:00 PM on Tuesday");
        assert_eq!(
            clock(zone("Australia/Sydney").unwrap(), now),
            "7:00 AM on Wednesday",
            "summer time there"
        );
        assert_eq!(
            clock(zone("America/New_York").unwrap(), utc("2026-07-01T20:00:00Z")),
            "4:00 PM on Wednesday"
        );
        assert_eq!(clock(zone("UTC-3:30").unwrap(), now), "4:30 PM on Tuesday");
    }

    /// BC and Alberta kept summer time after March 8, 2026 (tzdata 2026c); an old database is an hour off all winter.
    #[test]
    fn alberta_and_bc_kept_summer_time() {
        let now = utc(NOW);
        assert_eq!(
            clock(zone("America/Vancouver").unwrap(), now),
            "1:00 PM on Tuesday",
            "UTC-7"
        );
        assert_eq!(
            clock(zone("America/Edmonton").unwrap(), now),
            "2:00 PM on Tuesday",
            "UTC-6"
        );
        assert_eq!(
            clock(zone("America/Regina").unwrap(), now),
            "2:00 PM on Tuesday",
            "never changed"
        );
        assert_eq!(
            clock(zone("America/Los_Angeles").unwrap(), now),
            "12:00 PM on Tuesday",
            "the US still falls back"
        );
        assert_eq!(
            clock(zone("America/Vancouver").unwrap(), utc("2026-02-01T20:00:00Z")),
            "12:00 PM on Sunday",
            "before the change"
        );
    }

    #[test]
    fn fills_each_slot_with_its_zones_time() {
        let now = utc(NOW);
        assert_eq!(
            fill("Ooh, it's [TIME] in Morocco~\nTIME: Africa/Casablanca", now, home()),
            "Ooh, it's 8:00 PM on Tuesday in Morocco~\n-# Your time: <t:1797969600:t>"
        );
        assert_eq!(
            fill(
                "Tokyo: [TIME], New York: [TIME].\n**TIME: Asia/Tokyo**\n- TIME: America/New_York",
                now,
                home()
            ),
            "Tokyo: 5:00 AM on Wednesday, New York: 3:00 PM on Tuesday.\n-# Your time: <t:1797969600:t>"
        );
        assert_eq!(
            fill("```\nIt's [TIME].\ntime: utc\n```", now, home()),
            "It's 8:00 PM on Tuesday.\n-# Your time: <t:1797969600:t>"
        );
    }

    #[test]
    fn a_time_without_its_slot_is_added_and_a_bad_zone_is_owned_up_to() {
        let now = utc(NOW);
        assert_eq!(
            fill("Let me check the sundial!\nTIME: Asia/Tokyo", now, home()),
            "Let me check the sundial!\n🕒 Asia/Tokyo: 5:00 AM on Wednesday\n-# Your time: <t:1797969600:t>"
        );
        assert_eq!(
            fill("It's [TIME] there.\nTIME: Mars/Olympus", now, home()),
            "It's (a time I couldn't work out) there."
        );
        assert_eq!(
            fill("Hehe~ no idea where that is.", now, home()),
            "Hehe~ no idea where that is."
        );
    }

    fn calgary() -> Zone {
        zone("America/Edmonton").unwrap()
    }

    #[test]
    fn what_time_is_it_here_is_the_askers_own_zone() {
        let now = utc(NOW);
        assert_eq!(
            fill("It's [TIME]~\nTIME: here", now, calgary()),
            "It's 2:00 PM on Tuesday~"
        );
        assert_eq!(
            fill("It's [TIME]~\nTIME: Here", now, home()),
            "It's 1:00 PM on Tuesday~"
        );
        assert_eq!(
            fill("Hmm!\nTIME: here", now, calgary()),
            "Hmm!\n🕒 America/Edmonton: 2:00 PM on Tuesday",
            "named by its zone when it has no slot"
        );
        assert_eq!(
            fill("It's [TIME] there~\nTIME: America/Edmonton", now, calgary()),
            "It's 2:00 PM on Tuesday there~",
            "their own zone needs no second time"
        );
    }

    #[test]
    fn reads_when_something_happens() {
        let now = utc(NOW); // 1:00 PM in Vancouver, 2:00 PM in Calgary
        let at = |text: &str, home: Zone| moment(text, now, home).map(|t| t.timestamp());
        assert_eq!(at("18:00", home()), Some(1797987600), "6 PM in Vancouver");
        assert_eq!(at("18:00", calgary()), Some(1797984000), "6 PM in Calgary");
        assert_eq!(at("6pm", calgary()), Some(1797984000));
        assert_eq!(at("6:00 PM", calgary()), Some(1797984000));
        assert_eq!(at("11:00", home()), Some(1798048800), "gone today, so tomorrow");
        assert_eq!(at("today 11:00", home()), Some(1797962400), "today means today");
        assert_eq!(at("tomorrow at 6pm", home()), Some(1798074000));
        assert_eq!(at("friday 20:30 America/New_York", home()), Some(1798248600));
        assert_eq!(at("Fri 20:30 EST", calgary()), Some(1798248600), "the zone named wins");
        assert_eq!(at("tuesday 14:00", home()), Some(1797973200), "later today");
        assert_eq!(
            at("tuesday 11:00", home()),
            Some(1798567200),
            "gone today, so next week"
        );
        assert_eq!(at("2026-12-31 23:00 UTC", calgary()), Some(1798758000));
        assert_eq!(at("12am", home()), Some(1798009200), "midnight, tomorrow's");
        for not in [
            "soon",
            "25:00",
            "13pm",
            "6",
            "18:00 Atlantis",
            "someday 18:00",
            "18:7",
            "",
        ] {
            assert_eq!(at(not, home()), None, "{not}");
        }
    }

    #[test]
    fn a_time_something_happens_is_shown_in_each_readers_zone() {
        let now = utc(NOW);
        assert_eq!(
            fill("League 10 mans at [AT], your time!\nAT: 18:00", now, calgary()),
            "League 10 mans at <t:1797984000:t> (<t:1797984000:R>), your time!"
        );
        assert_eq!(
            fill("Raid [AT]~\n**AT: tomorrow 18:00**", now, home()),
            "Raid <t:1798074000:f> (<t:1798074000:R>)~",
            "another day shows the date"
        );
        assert_eq!(
            fill("Raid soon!\nAT: 18:00", now, calgary()),
            "Raid soon!\n🕒 <t:1797984000:t> (<t:1797984000:R>)",
            "a time with no slot is added"
        );
        assert_eq!(
            fill("Raid at [AT]!\nAT: whenever", now, calgary()),
            "Raid at (a time I couldn't work out)!"
        );
        assert_eq!(
            fill("Raid at [AT] tomorrow!", now, calgary()),
            "Raid at (a time I couldn't work out) tomorrow!",
            "a slot without its line isn't left showing"
        );
        assert_eq!(
            fill(
                "At [AT] it'll be [TIME] in Tokyo.\nAT: 18:00\nTIME: Asia/Tokyo",
                now,
                calgary()
            ),
            "At <t:1797984000:t> (<t:1797984000:R>) it'll be 5:00 AM on Wednesday in Tokyo.\n-# Your time: <t:1797969600:t>",
            "both kinds of line together"
        );
    }

    #[test]
    fn a_zone_is_saved_as_a_label_that_reads_back() {
        for label in ["America/Edmonton", "UTC", "UTC+5", "UTC+5:30", "UTC-3:30", "UTC-10"] {
            assert_eq!(zone(label).unwrap().label(), label);
        }
        assert_eq!(zone("calgary"), None, "Calgary is the AI's to name: America/Edmonton");
        assert_eq!(zone("pst").unwrap().label(), "America/Los_Angeles");
    }

    #[test]
    fn the_zone_the_ai_names_is_read_from_its_lines() {
        assert_eq!(super::named("Calgary~\nTIME: America/Edmonton"), Some(calgary()));
        assert_eq!(
            super::named("**TIME: Mars/Base**\n- time: UTC+5"),
            zone("UTC+5"),
            "the first that reads"
        );
        assert_eq!(super::named("TIME: here"), None);
        assert_eq!(super::named("America/Edmonton, I think"), None, "only from a line");
    }

    #[tokio::test]
    async fn each_person_keeps_their_own_zone() {
        let db = crate::db::Db::in_memory();
        assert_eq!(zone_of(&db, 1).await, home(), "nobody saved one: home");
        let calgary = calgary();
        db.call(move |c| save(c, 1, calgary)).await.unwrap();
        assert_eq!(zone_of(&db, 1).await, calgary);
        assert_eq!(zone_of(&db, 2).await, home(), "only theirs");
        let tokyo = zone("Asia/Tokyo").unwrap();
        db.call(move |c| save(c, 1, tokyo)).await.unwrap();
        assert_eq!(zone_of(&db, 1).await, tokyo, "a new one replaces the old");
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
        assert_eq!(home(), zone(HOME).unwrap());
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
            ("what time is it?", Some("TIME: here")),
            ("what's your favourite time of day?", None),
            ("play some songs by daft punk", None),
            ("tell everyone league 10 mans at 6pm", Some("AT: 18:00")),
            (
                "let the server know we raid tomorrow at 8:30pm eastern",
                Some("America/New_York"),
            ),
            ("remind everyone movie night is saturday at 7pm", Some("19:00")),
            ("we should play later tonight", None),
        ] {
            let prompt = format!("Sam says to you: {text}");
            let answer = crate::ai::patiently(&gemini, &system, &prompt).await;
            let lines: Vec<&str> = answer
                .lines()
                .filter(|l| l.contains(MARK) || l.contains(AT_MARK))
                .collect();
            let right = match want {
                Some(zone) => {
                    lines.iter().any(|l| l.contains(zone)) && (answer.contains(SLOT) || answer.contains(AT_SLOT))
                }
                None => lines.is_empty(),
            };
            println!(
                "{} {text}\n    {}\n    -> {}",
                if right { "ok   " } else { "WRONG" },
                answer.replace('\n', " / "),
                fill(&answer, Utc::now(), home()).replace('\n', " / ")
            );
            if !right {
                wrong.push(text);
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
