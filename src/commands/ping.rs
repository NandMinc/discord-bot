//! `/ping`: checks the bot is alive and shows its gateway latency.

use std::time::Duration;

use crate::{Context, Error};

/// Check that the bot is alive
#[poise::command(slash_command)]
pub async fn ping(ctx: Context<'_>) -> Result<(), Error> {
    let latency = ctx.ping().await;
    ctx.say(reply(latency)).await?;
    Ok(())
}

/// The reply text. Poise reports a latency of zero until the first heartbeat, so zero means "not known yet".
pub fn reply(latency: Duration) -> String {
    if latency.is_zero() {
        "Pong!".to_owned()
    } else {
        format!("Pong! Gateway latency: {} ms.", latency.as_millis())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_the_latency_in_milliseconds() {
        assert_eq!(reply(Duration::from_millis(42)), "Pong! Gateway latency: 42 ms.");
    }

    #[test]
    fn leaves_out_a_latency_not_known_yet() {
        assert_eq!(reply(Duration::ZERO), "Pong!");
    }
}
