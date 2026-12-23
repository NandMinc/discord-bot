//! `/timezone [place]`: saves your time zone, so "what time is it?" and the times she announces are yours (#92).

use chrono::Utc;

use crate::time::Zone;
use crate::{Context, Error};

/// What `/timezone` says once a zone is saved.
pub fn saved(zone: Zone, now: chrono::DateTime<Utc>) -> String {
    format!(
        "Saved: your time zone is **{}** (it's {} there). \"What time is it?\" and the times I announce now use it.",
        zone.label(),
        crate::time::clock(zone, now)
    )
}

/// What `/timezone` says with no place.
pub fn shown(zone: Option<Zone>) -> String {
    match zone {
        Some(zone) => format!(
            "Your time zone is **{}**. Change it with `/timezone <place>`.",
            zone.label()
        ),
        None => format!(
            "You haven't saved a time zone, so I use **{}**. Save yours with `/timezone <place>`, like `/timezone Calgary`.",
            crate::time::HOME
        ),
    }
}

/// Saves your time zone, or shows it
#[poise::command(slash_command, user_cooldown = 5, ephemeral)]
pub async fn timezone(
    ctx: Context<'_>,
    #[description = "Your city, country or time zone, like Calgary or MST (leave out to see yours)"]
    #[max_length = 100]
    place: Option<String>,
) -> Result<(), Error> {
    let user = ctx.author().id.get();
    let db = ctx.data().db.clone();
    let Some(place) = place.filter(|place| !place.trim().is_empty()) else {
        let zone = db.call(move |c| crate::time::saved(c, user)).await?;
        ctx.say(shown(zone)).await?;
        return Ok(());
    };
    ctx.defer_ephemeral().await?;
    let now = Utc::now();
    // A zone, abbreviation or big city reads alone; any other place, the AI names its zone.
    let zone = match crate::time::zone(&place) {
        Some(zone) => Some(zone),
        None => match &ctx.data().ai {
            Some(ai) => {
                let asked = super::time::question(ctx.author().display_name(), Some(place.trim()));
                ai.try_ask(&super::time::instructions(), &asked, now)
                    .await
                    .ok()
                    .and_then(|answer| crate::time::named(&answer))
            }
            None => None,
        },
    };
    let Some(zone) = zone else {
        ctx.say(format!(
            "I couldn't find a time zone for \"{}\". Try a big city near you, or a zone like `MST` or `UTC-7`.",
            place.trim()
        ))
        .await?;
        return Ok(());
    };
    db.call(move |c| crate::time::save(c, user, zone)).await?;
    ctx.say(saved(zone, now)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_was_saved_and_what_is_used() {
        let calgary = crate::time::zone("America/Edmonton").unwrap();
        let now = "2026-12-22T20:00:00Z".parse().unwrap();
        assert!(saved(calgary, now).contains("**America/Edmonton** (it's 2:00 PM on Tuesday there)"));
        assert!(shown(Some(calgary)).contains("**America/Edmonton**"));
        assert!(shown(None).contains("**America/Vancouver**"), "home when none is saved");
    }
}
