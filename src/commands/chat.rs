//! `/chat`: ask the AI (Gemini's free tier) something, such as a game recommendation.

use poise::CreateReply;
use poise::serenity_prelude as serenity;

use crate::{Context, Error};

/// `/chat`'s instructions for the model: its voice, and what it's good at.
pub const CHAT_INSTRUCTIONS: &str = "You are a friendly, casual assistant in a Discord server for a group of friends. \
You're especially good at recommending video games: use what the person says they like, suggest a few specific \
games, and give a one-line reason for each. Keep every answer under 1,500 characters and use Discord markdown.";

/// Discord's limit for a message.
const DISCORD_LIMIT: usize = 2000;
/// How much of the question to echo above the answer.
const QUESTION_ECHO: usize = 200;

/// Ask the AI something, like a game recommendation
#[poise::command(slash_command, user_cooldown = 10)]
pub async fn chat(
    ctx: Context<'_>,
    #[description = "What to ask"]
    #[max_length = 1000]
    message: String,
) -> Result<(), Error> {
    let answer = match &ctx.data().ai {
        None => "AI isn't set up on this bot: it needs a GEMINI_API_KEY (see .env.example).".to_owned(),
        Some(ai) => {
            // Gemini can take longer than the 3 seconds Discord waits for a first response.
            ctx.defer().await?;
            ai.ask(CHAT_INSTRUCTIONS, &message, chrono::Utc::now()).await
        }
    };
    // No mentions at all: whatever the model writes, a reply never pings anyone.
    let reply = CreateReply::default()
        .content(format_reply(&message, &answer))
        .allowed_mentions(serenity::CreateAllowedMentions::new());
    ctx.send(reply).await?;
    Ok(())
}

/// The message: the question quoted on one line, then the answer, cut to fit Discord's limit.
pub fn format_reply(question: &str, answer: &str) -> String {
    let question = shorten(
        &question.split_whitespace().collect::<Vec<_>>().join(" "),
        QUESTION_ECHO,
    );
    let message = format!("> {question}\n{answer}");
    shorten(&message, DISCORD_LIMIT)
}

/// `text` cut to at most `max` characters, ending in "…" when cut.
fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut cut: String = text.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_the_question_above_the_answer() {
        assert_eq!(
            format_reply("co-op games?", "Try It Takes Two."),
            "> co-op games?\nTry It Takes Two."
        );
    }

    #[test]
    fn the_quoted_question_stays_on_one_line() {
        assert_eq!(format_reply("a\nb  c", "x"), "> a b c\nx");
    }

    #[test]
    fn a_long_question_is_shortened() {
        let reply = format_reply(&"q".repeat(500), "x");
        let first_line = reply.lines().next().unwrap();
        assert_eq!(first_line.chars().count(), 2 + QUESTION_ECHO);
        assert!(first_line.ends_with('…'));
    }

    #[test]
    fn the_reply_fits_discords_limit() {
        // Multi-byte characters: the limit is in characters, and a cut must not split one.
        let reply = format_reply("q", &"é".repeat(5000));
        assert_eq!(reply.chars().count(), DISCORD_LIMIT);
        assert!(reply.ends_with('…'));
    }

    #[test]
    fn a_reply_at_the_limit_is_not_cut() {
        let answer = "a".repeat(DISCORD_LIMIT - 4);
        assert_eq!(format_reply("q", &answer), format!("> q\n{answer}"));
    }
}
