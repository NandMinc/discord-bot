//! Finding pictures: Google Images through SerpApi when there's a key, otherwise (or when its month is used up)
//! Openverse, which needs none but takes only 10 searches a day from one address. Both filter adult pictures.

use std::error::Error as StdError;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::LazyLock;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{Url, redirect};
use serde_json::Value;

use super::{GOOGLE, Gallery, Image, Images, MAX_IMAGES, OPENVERSE};

/// Its light Google Images engine: the same pictures and price as the full one, usually sooner (1 to 7 s against 3 to 7).
const SERPAPI: &str = "https://serpapi.com/search.json";
const OPENVERSE_URL: &str = "https://api.openverse.org/v1/images/";

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .user_agent("discord-bot (github.com/NandMinc/discord-bot)")
        .timeout(Duration::from_secs(15))
        .build()
        .expect("an HTTP client")
});

/// For looking at pictures on any site a search found. It never reaches the network the bot runs in: see [`Public`].
static OUTSIDE: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        // Discord fetches the picture itself, so ask what Discord would get.
        .user_agent("Mozilla/5.0 (compatible; Discordbot/2.0; +https://discordapp.com)")
        .timeout(Duration::from_secs(3))
        .no_proxy()
        .dns_resolver(std::sync::Arc::new(Public))
        .redirect(redirect::Policy::custom(|next| {
            if next.previous().len() > 3 || !is_outside(next.url()) {
                next.stop()
            } else {
                next.follow()
            }
        }))
        .build()
        .expect("an HTTP client")
});

/// Looks names up like usual, but only gives addresses on the public internet.
struct Public;

impl Resolve for Public {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let found = tokio::net::lookup_host((name.as_str(), 0)).await?;
            let public: Vec<SocketAddr> = found.filter(|a| is_public(a.ip())).collect();
            if public.is_empty() {
                return Err(Box::<dyn StdError + Send + Sync>::from("not a public address"));
            }
            Ok(Box::new(public.into_iter()) as Addrs)
        })
    }
}

fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => is_public_v4(ip),
        IpAddr::V6(ip) => match ip.to_ipv4_mapped() {
            Some(ip) => is_public_v4(ip),
            // 2000::/3 is the public internet; 2002::/16 and 2001::/32 can wrap a private IPv4 address.
            None => {
                let s = ip.segments();
                (s[0] & 0xe000) == 0x2000 && s[0] != 0x2002 && !(s[0] == 0x2001 && s[1] == 0)
            }
        },
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    !(ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_documentation()
        || a == 0
        || a >= 224
        || (a == 100 && (64..128).contains(&b)) // shared by providers, and Tailscale
        || (a == 192 && b == 0)
        || (a == 198 && (18..20).contains(&b)))
}

/// A normal web address: a name rather than an IP (those skip [`Public`]), on the usual port.
fn is_outside(url: &Url) -> bool {
    url.scheme() == "https" && url.port().is_none() && url.domain().is_some()
}

/// Whether the picture itself can be shown: many sites refuse, or answer with a web page.
pub async fn loads(link: &str) -> bool {
    let Ok(url) = Url::parse(link) else { return false };
    if !is_outside(&url) {
        return false;
    }
    // Only the headers are read; the picture isn't downloaded.
    let Ok(response) = OUTSIDE.get(url).send().await else {
        return false;
    };
    let kind = response.headers().get(reqwest::header::CONTENT_TYPE);
    response.status().is_success() && kind.and_then(|k| k.to_str().ok()).is_some_and(shows)
}

/// The kinds of picture Discord shows.
fn shows(kind: &str) -> bool {
    let kind = kind.split(';').next().unwrap_or_default().trim();
    ["image/jpeg", "image/jpg", "image/png", "image/gif", "image/webp"].contains(&kind)
}

/// Looks for pictures. `Ok` can have none; `Err` means nobody could be asked.
pub async fn search(images: &Images, query: &str) -> Result<Gallery, String> {
    let gallery = |source, images| Gallery {
        query: query.to_owned(),
        source,
        images,
    };
    if let Some(key) = &images.serpapi_key {
        let asked = [
            ("engine", "google_images_light"),
            ("q", query),
            ("safe", "active"),
            ("api_key", key),
        ];
        match ask(SERPAPI, &asked).await.and_then(|body| read_serpapi(&body)) {
            Ok(found) => return Ok(gallery(GOOGLE, found)),
            Err(why) => eprintln!("images: SerpApi: {why}. Asking Openverse."),
        }
    }
    let size = MAX_IMAGES.to_string();
    let asked = [("q", query), ("page_size", &size), ("mature", "false")];
    let found = ask(OPENVERSE_URL, &asked)
        .await
        .and_then(|body| read_openverse(&body))?;
    Ok(gallery(OPENVERSE, found))
}

async fn ask(url: &str, asked: &[(&str, &str)]) -> Result<Value, String> {
    // Without the link: it has the key in it.
    let failed = |e: reqwest::Error| e.without_url().to_string();
    let response = CLIENT.get(url).query(asked).send().await.map_err(failed)?;
    let status = response.status();
    let body: Value = response
        .json()
        .await
        .map_err(|e| format!("HTTP {status}: {}", failed(e)))?;
    if status.is_success() {
        return Ok(body);
    }
    let why = body["error"]
        .as_str()
        .or(body["detail"].as_str())
        .unwrap_or("no reason");
    Err(format!("HTTP {status}: {why}"))
}

fn read_serpapi(body: &Value) -> Result<Vec<Image>, String> {
    match (body["images_results"].as_array(), body["error"].as_str()) {
        (Some(found), _) => Ok(images(found, |i| Image {
            title: text(&i["title"]),
            page: text(&i["link"]),
            full: text(&i["original"]),
            small: text(&i["thumbnail"]),
            credit: text(&i["source"]),
        })),
        // Finding nothing is an "error" too: "Google hasn't returned any results for this query."
        (None, Some(why)) if why.contains("any results") => Ok(Vec::new()),
        (None, why) => Err(why.unwrap_or("no pictures in the answer").to_owned()),
    }
}

fn read_openverse(body: &Value) -> Result<Vec<Image>, String> {
    let found = body["results"].as_array().ok_or("no pictures in the answer")?;
    Ok(images(found, |i| Image {
        title: text(&i["title"]),
        page: text(&i["foreign_landing_url"]),
        full: text(&i["url"]),
        small: text(&i["thumbnail"]),
        credit: credit(&text(&i["creator"]), &text(&i["license"]), &text(&i["license_version"])),
    }))
}

/// These pictures are free to show as long as it says whose they are.
fn credit(creator: &str, license: &str, version: &str) -> String {
    let license = match license {
        "" => String::new(),
        "cc0" | "pdm" => "public domain".to_owned(),
        l => format!("CC {} {version}", l.to_uppercase()).trim_end().to_owned(),
    };
    let parts = [creator, &license];
    parts
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

fn text(value: &Value) -> String {
    let text = value.as_str().unwrap_or_default();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first [`MAX_IMAGES`] whose links Discord takes: one bad link and it refuses the whole message.
fn images(found: &[Value], read: impl Fn(&Value) -> Image) -> Vec<Image> {
    let link = |l: &str| l.len() <= 2000 && Url::parse(l).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    let usable = found.iter().map(read);
    let usable = usable.filter(|i| [&i.page, &i.full, &i.small].into_iter().all(|l| link(l)));
    usable.take(MAX_IMAGES).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_google_images() {
        let good = json!({"title": "Apple\n pie", "link": "https://a.com/pie", "original": "https://a.com/pie.jpg",
            "thumbnail": "https://serpapi.com/t.jpeg", "source": "A"});
        let mut bad = good.clone();
        bad["original"] = json!("x-raw-image:///123");
        let mut results = vec![bad];
        results.extend(vec![good; 30]);
        let found = read_serpapi(&json!({ "images_results": results })).unwrap();
        assert_eq!(found.len(), MAX_IMAGES);
        assert_eq!(
            found[0],
            Image {
                title: "Apple pie".into(),
                page: "https://a.com/pie".into(),
                full: "https://a.com/pie.jpg".into(),
                small: "https://serpapi.com/t.jpeg".into(),
                credit: "A".into(),
            }
        );
    }

    #[test]
    fn finding_nothing_is_not_running_out() {
        let nothing = json!({"error": "Google hasn't returned any results for this query."});
        assert_eq!(read_serpapi(&nothing), Ok(vec![]));
        assert!(read_serpapi(&json!({"error": "Your account has run out of searches."})).is_err());
        assert!(read_serpapi(&json!({})).is_err());
    }

    #[test]
    fn reads_openverse_and_credits_the_photographer() {
        let body = json!({"results": [{"title": "red apples", "url": "https://f.com/1.jpg", "creator": "mc559",
            "foreign_landing_url": "https://f.com/1", "thumbnail": "https://o.org/1/thumb/", "license": "by-nc",
            "license_version": "2.0"}]});
        let found = read_openverse(&body).unwrap();
        assert_eq!(found[0].credit, "mc559, CC BY-NC 2.0");
        assert_eq!(credit("", "cc0", "1.0"), "public domain");
        assert!(read_openverse(&json!({})).is_err());
    }

    #[test]
    fn the_home_network_is_out_of_reach() {
        for ip in [
            "127.0.0.1",
            "10.0.0.5",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.100.1.1",
            "0.0.0.0",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.1.1",
            "2002:c0a8:101::1",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "151.101.1.140", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        for (url, outside) in [
            ("https://example.com/a.jpg", true),
            ("http://example.com/a.jpg", false),
            ("https://192.168.1.1/a.jpg", false),
            ("https://[::1]/a.jpg", false),
            ("https://example.com:8443/a.jpg", false),
        ] {
            assert_eq!(is_outside(&Url::parse(url).unwrap()), outside, "{url}");
        }
    }

    #[tokio::test]
    async fn a_name_for_this_computer_is_refused() {
        let name: Name = "localhost".parse().unwrap();
        assert!(Public.resolve(name).await.is_err());
    }

    #[test]
    fn only_pictures_discord_shows() {
        assert!(shows("image/jpeg") && shows("image/png; charset=binary"));
        assert!(!shows("text/html") && !shows("image/svg+xml") && !shows("image/avif"));
    }

    /// The real services, by hand: `cargo test real_search -- --ignored --nocapture`. Uses one search of each.
    #[tokio::test]
    #[ignore = "asks SerpApi and Openverse"]
    async fn real_search() {
        dotenvy::dotenv().ok();
        let key = std::env::var("SERPAPI_KEY").ok().filter(|k| !k.trim().is_empty());
        let keys = if key.is_some() { vec![key, None] } else { vec![None] };
        for key in keys {
            let found = search(&Images::new(key), "red apples").await.unwrap();
            println!("{}: {}", found.source, found.images.len());
            assert!(!found.images.is_empty());
            for image in found.images.iter().take(5) {
                println!("  {} {} ({})", loads(&image.full).await, image.full, image.credit);
            }
        }
    }
}
