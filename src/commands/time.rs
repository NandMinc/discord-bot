//! `/time <place>`: what time it is somewhere, in her voice (#90). The work is in `src/time.rs`, shared with "@bot what
//! time is it in Morocco?".

use chrono::{DateTime, Utc};
use poise::serenity_prelude as serenity;

use crate::mentions::{OWN_WORDS, PERSONALITY, fit_discord};
use crate::time::Zone;
use crate::{Context, Error};

/// The place `/time` is about: what they typed, or `None` for their own zone (`/timezone`, #92).
pub fn place(typed: Option<&str>) -> Option<String> {
    let typed = typed.unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    (!typed.is_empty()).then_some(typed)
}

/// What the AI is asked for `/time`.
pub fn question(asker: &str, place: Option<&str>) -> String {
    match place {
        Some(place) => format!("{asker} says to you: what time is it in {place}?"),
        None => format!("{asker} says to you: what time is it?"),
    }
}

/// The answer without the AI: `None` if `place` isn't a zone the bot can read alone.
pub fn plain(place: Option<&str>, zone: Zone, now: DateTime<Utc>) -> Option<String> {
    match place {
        Some(place) => crate::time::plain(place, now),
        None => Some(format!("It's {} ({}).", crate::time::clock(zone, now), zone.label())),
    }
}

/// What she's told for `/time`: who she is and how to name the time.
pub fn instructions() -> String {
    format!("{PERSONALITY}{}{OWN_WORDS}", crate::time::INSTRUCTIONS)
}

/// What time it is somewhere
#[poise::command(slash_command, user_cooldown = 5)]
pub async fn time(
    ctx: Context<'_>,
    #[description = "A city, country or time zone, like Morocco, Tokyo or PST (default: yours, see /timezone)"]
    #[max_length = 100]
    place: Option<String>,
) -> Result<(), Error> {
    let place = self::place(place.as_deref());
    // The AI can take longer than the 3 seconds Discord waits.
    ctx.defer().await?;
    let now = Utc::now();
    let zone = crate::time::zone_of(&ctx.data().db, ctx.author().id.get()).await;
    let place = place.as_deref();
    let answer = match &ctx.data().ai {
        Some(ai) => match ai
            .try_ask(&instructions(), &question(ctx.author().display_name(), place), now)
            .await
        {
            Ok(answer) => crate::time::fill(&answer, now, zone),
            // Out of usage or busy: a plain answer if the place is a zone she can read without it.
            Err(why) => plain(place, zone, now).unwrap_or(why),
        },
        None => plain(place, zone, now)
            .unwrap_or_else(|| "I can only read time zones and big cities without the AI, like `/time Tokyo`.".into()),
    };
    let reply = poise::CreateReply::default()
        .content(fit_discord(&answer))
        .allowed_mentions(serenity::CreateAllowedMentions::new());
    ctx.send(reply).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_place_means_their_own_zone() {
        assert_eq!(place(None), None);
        assert_eq!(place(Some("   ")), None);
        assert_eq!(place(Some(" new   york ")).as_deref(), Some("new york"));
        let now = "2026-12-22T20:00:00Z".parse().unwrap();
        let calgary = crate::time::zone("America/Edmonton").unwrap();
        assert_eq!(
            plain(None, calgary, now).as_deref(),
            Some("It's 2:00 PM on Tuesday (America/Edmonton).")
        );
        assert_eq!(
            plain(Some("Tokyo"), calgary, now).as_deref(),
            Some("It's 5:00 AM on Wednesday in Tokyo.")
        );
        assert_eq!(plain(Some("Morocco"), calgary, now), None);
    }

    #[test]
    fn she_is_asked_in_her_voice_how_to_name_the_time() {
        assert_eq!(
            question("Matt", Some("Morocco")),
            "Matt says to you: what time is it in Morocco?"
        );
        assert_eq!(question("Matt", None), "Matt says to you: what time is it?");
        let told = instructions();
        assert!(told.starts_with(PERSONALITY));
        assert!(told.contains(crate::time::INSTRUCTIONS));
        assert!(
            told.contains(OWN_WORDS),
            "examples have slots, so she needs to know to fill them"
        );
    }

    /// The real Gemini, by hand: `cargo test real_time_command -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks Gemini"]
    async fn real_time_command() {
        dotenvy::dotenv().ok();
        let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
        let gemini = crate::ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
        let mut wrong = Vec::new();
        for (place, want) in [
            (Some("Morocco"), Some("Africa/Casablanca")),
            (Some("Kathmandu"), Some("Asia/Kathmandu")),
            (Some("UTC+5"), Some("UTC+5")),
            (Some("Calgary"), Some("America/Edmonton")),
            (None, Some("TIME: here")),
            (Some("Atlantis"), None),
        ] {
            let answer = crate::ai::patiently(&gemini, &instructions(), &question("Sam", place)).await;
            let named = answer.lines().any(|l| l.contains("TIME:"));
            let right = match want {
                Some(zone) => answer.contains(zone) && answer.contains(crate::time::SLOT),
                None => !named,
            };
            let shown = crate::time::fill(&answer, Utc::now(), crate::time::home());
            println!(
                "{} {place:?}: {}",
                if right { "ok   " } else { "WRONG" },
                shown.replace('\n', " / ")
            );
            if !right {
                wrong.push(place);
            }
        }
        assert!(wrong.is_empty(), "{wrong:?}");
    }
}
