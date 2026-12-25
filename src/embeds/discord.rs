//! The Discord side of fixed embeds: the message handler. Decisions live in `super`.
//!
//! Needs the Message Content intent (on since #19) to see links in messages that don't mention the bot, and Manage
//! Messages to hide the original preview. Without Manage Messages the fixed link is still posted.

use std::sync::LazyLock;
use std::time::Duration;

use poise::serenity_prelude as serenity;
use serenity::futures::future::join_all;
use serenity::{CreateAllowedMentions, CreateMessage, EditMessage};

use crate::{Data, Error};

/// One HTTP client for the fixers' pages. They show their preview tags only to link-preview bots, so it says it's
/// Discord's, which is what reads those pages anyway.
static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("Mozilla/5.0 (compatible; Discordbot/2.0; +https://discordapp.com)")
        .build()
        .expect("HTTP client")
});

/// The same, but it doesn't follow redirects: where Instagram's fixers redirect to says whether they have the post.
static INSTAGRAM: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("Mozilla/5.0 (compatible; Discordbot/2.0; +https://discordapp.com)")
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("HTTP client")
});
/// How long to wait before asking a fixer that failed again.
const PAUSE: Duration = Duration::from_secs(2);

/// Whether the Instagram fixer page at `url` has the post, so Discord's preview of it will show something.
async fn has_post(url: &str) -> bool {
    let Ok(response) = INSTAGRAM.get(url).send().await else {
        return false;
    };
    let status = response.status();
    let redirect = response.headers().get(reqwest::header::LOCATION);
    let redirect = redirect.and_then(|to| to.to_str().ok()).map(str::to_owned);
    let html = if status.is_success() {
        response.text().await.unwrap_or_default()
    } else {
        String::new()
    };
    super::has_post(status.as_u16(), redirect.as_deref(), &html)
}

/// The first of `urls` that has the post, trying them in order with a `pause` between.
async fn first_with_post(urls: Vec<String>, pause: Duration) -> Option<String> {
    for (i, url) in urls.into_iter().enumerate() {
        if i > 0 {
            tokio::time::sleep(pause).await;
        }
        if has_post(&url).await {
            return Some(url);
        }
        eprintln!("embeds: no post at {url}");
    }
    None
}

/// The link to reply with, or `None` if no fixer has the post. Only Instagram's need checking (#101): the first fixer
/// twice, as it often works a moment later, then the backup.
async fn working(link: String) -> Option<String> {
    if super::site(&link) != Some("Instagram") {
        return Some(link);
    }
    let backup = link.replacen(super::INSTAGRAM, super::INSTAGRAM_BACKUP, 1);
    first_with_post(vec![link.clone(), link, backup], PAUSE).await
}

/// What the post at a fixed link says, for the AI (#49). `None` on any failure.
pub async fn read(link: &str) -> Option<String> {
    // Only the first fixer's page has words, and following its redirect would describe Instagram's login page.
    let instagram = super::site(link) == Some("Instagram");
    let client = if instagram { &INSTAGRAM } else { &CLIENT };
    let link = &link.replacen(super::INSTAGRAM_BACKUP, super::INSTAGRAM, 1);
    let response = client.get(link).send().await.ok()?.error_for_status().ok()?;
    let html = response.text().await.ok()?;
    super::describe_page(link, &html)
}

/// Handles the events fixed embeds care about. Errors are logged, never fatal.
pub async fn on_event(framework: poise::FrameworkContext<'_, Data, Error>, event: &serenity::FullEvent) {
    if let serenity::FullEvent::Message { new_message } = event
        && let Err(e) = on_message(framework.serenity_context, new_message).await
    {
        eprintln!("embeds: {e}");
    }
}

async fn on_message(ctx: &serenity::Context, message: &serenity::Message) -> Result<(), Error> {
    if message.author.bot {
        return Ok(());
    }
    let found = super::find_links(&message.content);
    let count = found.len();
    let links: Vec<String> = join_all(found.into_iter().map(working))
        .await
        .into_iter()
        .flatten()
        .collect();
    if links.is_empty() {
        return Ok(()); // no links, or no fixer has them: Discord's own preview is better than nothing
    }

    // Hide Discord's own preview of the original (it can't play the video). Their message itself stays.
    // Not when a link is missing from the reply: hiding is for all of a message's previews or none.
    let hide = EditMessage::new().suppress_embeds(true);
    if links.len() == count
        && let Err(e) = message.channel_id.edit_message(&ctx.http, message.id, hide).await
    {
        eprintln!("embeds: couldn't hide the original preview (needs Manage Messages): {e}");
    }

    let reply = CreateMessage::new()
        .content(super::reply_text(&links))
        .reference_message(message)
        // No pings at all, not even the reply notification.
        .allowed_mentions(CreateAllowedMentions::new().replied_user(false));
    message.channel_id.send_message(&ctx.http, reply).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    /// A web server that gives these answers, one per request, and its address.
    async fn fixer(answers: Vec<&'static str>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/reel/A1/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            for answer in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = stream.read(&mut [0; 2048]).await;
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        url
    }

    const GAVE_UP: &str = "HTTP/1.1 302 Found\r\nLocation: https://instagram.com/reel/A1/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const HAS_IT: &str = "HTTP/1.1 200 OK\r\nContent-Length: 42\r\nConnection: close\r\n\r\n<meta property=\"og:video\" content=\"/v/1\"/>";
    const TO_VIDEO: &str =
        "HTTP/1.1 302 Found\r\nLocation: https://a.fbcdn.net/v.mp4\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    #[tokio::test]
    async fn a_failing_instagram_fixer_is_asked_again_and_then_the_backup() {
        let try_all = |main: String, backup: String| first_with_post(vec![main.clone(), main, backup], Duration::ZERO);

        let main = fixer(vec![HAS_IT]).await;
        assert_eq!(try_all(main.clone(), String::new()).await, Some(main));
        let main = fixer(vec![GAVE_UP, HAS_IT]).await;
        assert_eq!(try_all(main.clone(), String::new()).await, Some(main));
        let (main, backup) = (fixer(vec![GAVE_UP, GAVE_UP]).await, fixer(vec![TO_VIDEO]).await);
        assert_eq!(try_all(main, backup.clone()).await, Some(backup));
        let (main, backup) = (fixer(vec![GAVE_UP, GAVE_UP]).await, fixer(vec![GAVE_UP]).await);
        assert_eq!(try_all(main, backup).await, None, "no reply, rather than a login page");
    }

    #[tokio::test]
    async fn other_sites_are_not_checked() {
        let link = "https://vxreddit.com/r/a/comments/b".to_owned();
        assert_eq!(working(link.clone()).await, Some(link));
    }

    /// The real sites: `cargo test real_instagram -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore = "asks the real fixers"]
    async fn real_instagram() {
        let good = "https://uuinstagram.com/reel/DhUCDfPO1x8/";
        println!("{:?}", working(good.into()).await);
        println!("backup: {}", has_post(&good.replacen("uu", "kk", 1)).await);
        println!("{:?}", read(good).await);
        let missing = "https://uuinstagram.com/reel/DhZZZZZZZZZ/";
        assert_eq!(working(missing.into()).await, None);
        assert_eq!(read(missing).await, None);
    }
}
