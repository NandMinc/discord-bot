//! `/time <place>`: what time it is somewhere, in her voice (#90). The work is in `src/time.rs`, shared with "@bot what
//! time is it in Morocco?".

use chrono::Utc;
use poise::serenity_prelude as serenity;

use crate::mentions::{OWN_WORDS, PERSONALITY, fit_discord};
use crate::{Context, Error};

/// The place `/time` is about: what they typed, or home when they typed nothing.
pub fn place(typed: Option<&str>) -> String {
    let typed = typed.unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    if typed.is_empty() {
        crate::time::HOME
            .rsplit('/')
            .next()
            .unwrap_or("Vancouver")
            .replace('_', " ")
    } else {
        typed
    }
}

/// What the AI is asked for `/time`.
pub fn question(asker: &str, place: &str) -> String {
    format!("{asker} says to you: what time is it in {place}?")
}

/// What she's told for `/time`: who she is and how to name the time.
pub fn instructions() -> String {
    format!("{PERSONALITY}{}{OWN_WORDS}", crate::time::INSTRUCTIONS)
}

/// What time it is somewhere
#[poise::command(slash_command, user_cooldown = 5)]
pub async fn time(
    ctx: Context<'_>,
    #[description = "A city, country or time zone, like Morocco, Tokyo or PST (default: here)"]
    #[max_length = 100]
    place: Option<String>,
) -> Result<(), Error> {
    let place = self::place(place.as_deref());
    // The AI can take longer than the 3 seconds Discord waits.
    ctx.defer().await?;
    let now = Utc::now();
    let answer = match &ctx.data().ai {
        Some(ai) => match ai
            .try_ask(&instructions(), &question(ctx.author().display_name(), &place), now)
            .await
        {
            Ok(answer) => crate::time::fill(&answer, now),
            // Out of usage or busy: a plain answer if the place is a zone she can read without it.
            Err(why) => crate::time::plain(&place, now).unwrap_or(why),
        },
        None => crate::time::plain(&place, now)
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
    fn no_place_means_home() {
        assert_eq!(place(None), "Vancouver");
        assert_eq!(place(Some("   ")), "Vancouver");
        assert_eq!(place(Some(" new   york ")), "new york");
        assert!(crate::time::zone(&place(None)).is_some());
    }

    #[test]
    fn she_is_asked_in_her_voice_how_to_name_the_time() {
        assert_eq!(
            question("Matt", "Morocco"),
            "Matt says to you: what time is it in Morocco?"
        );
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
            ("Morocco", Some("Africa/Casablanca")),
            ("Kathmandu", Some("Asia/Kathmandu")),
            ("UTC+5", Some("UTC+5")),
            ("Vancouver", Some("America/Vancouver")),
            ("Atlantis", None),
        ] {
            let answer = crate::ai::patiently(&gemini, &instructions(), &question("Sam", place)).await;
            let named = answer.lines().any(|l| l.contains("TIME:"));
            let right = match want {
                Some(zone) => answer.contains(zone) && answer.contains(crate::time::SLOT),
                None => !named,
            };
            let shown = crate::time::fill(&answer, Utc::now());
            println!(
                "{} {place}: {}",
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
