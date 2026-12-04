//! Public, source-attributed football headlines.
//!
//! RSS content is untrusted input. We keep it as plain text, validate outgoing
//! links, identify the publisher, and never turn a feed title into an asserted
//! Sherlock fact. The endpoint contains editorial headlines only; private
//! player, campaign, and account data remains behind Telegram authentication.

use axum::{Json, routing::get};
use chrono::{DateTime, Utc};
use reqwest::{Client, header::ACCEPT};
use rss::Channel;
use serde::Serialize;
use std::{
    collections::HashSet,
    io::Cursor,
    sync::OnceLock,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, RwLock};
use url::Url;

const CACHE_TTL: Duration = Duration::from_secs(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(9);
const MAX_FEED_BYTES: usize = 1_500_000;
const MAX_ITEMS: usize = 60;

#[derive(Clone, Copy)]
struct FeedSource {
    name: &'static str,
    url: &'static str,
    lang: &'static str,
}

// These are the active publisher feeds already used by the legacy editorial
// pipeline. Disabled feeds and feeds with known encoding/security failures are
// intentionally not reintroduced here.
const FEEDS: &[FeedSource] = &[
    FeedSource {
        name: "BBC Sport",
        url: "https://feeds.bbci.co.uk/sport/football/rss.xml",
        lang: "en",
    },
    FeedSource {
        name: "The Guardian",
        url: "https://www.theguardian.com/football/rss",
        lang: "en",
    },
    FeedSource {
        name: "Чемпионат",
        url: "https://www.championat.com/rss/news/football/",
        lang: "ru",
    },
    FeedSource {
        name: "Спорт-Экспресс",
        url: "https://www.sport-express.ru/services/materials/news/se/",
        lang: "ru",
    },
    FeedSource {
        name: "Marca",
        url: "https://e00-marca.uecdn.es/rss/futbol/primera-division.xml",
        lang: "es",
    },
    FeedSource {
        name: "Mundo Deportivo",
        url: "https://www.mundodeportivo.com/feed/rss/futbol",
        lang: "es",
    },
    FeedSource {
        name: "Foot Mercato",
        url: "https://www.footmercato.net/flux-rss",
        lang: "fr",
    },
    FeedSource {
        name: "Sky Sports",
        url: "https://www.skysports.com/rss/11095",
        lang: "en",
    },
];

#[derive(Clone, Debug, Serialize)]
pub struct NewsItem {
    pub title: String,
    pub url: String,
    pub source: String,
    pub lang: String,
    pub published_at: Option<String>,
    pub summary: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct NewsSourceStatus {
    pub name: String,
    pub lang: String,
    pub available: bool,
    pub item_count: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct NewsResponse {
    pub items: Vec<NewsItem>,
    pub sources: Vec<NewsSourceStatus>,
    pub refreshed_at: String,
    pub stale: bool,
}

struct CachedNews {
    fetched_at: Instant,
    response: NewsResponse,
}

struct NewsService {
    client: Client,
    cache: RwLock<Option<CachedNews>>,
    refresh_lock: Mutex<()>,
}

impl NewsService {
    fn new() -> Self {
        let client = Client::builder()
            .user_agent("SherlockFootballNews/0.1")
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            client,
            cache: RwLock::new(None),
            refresh_lock: Mutex::new(()),
        }
    }

    async fn load(&self) -> NewsResponse {
        if let Some(cached) = self.fresh_cache().await {
            return cached;
        }

        let _refresh = self.refresh_lock.lock().await;
        if let Some(cached) = self.fresh_cache().await {
            return cached;
        }

        let fresh = self.fetch_all().await;
        if fresh.sources.iter().any(|source| source.available) {
            *self.cache.write().await = Some(CachedNews {
                fetched_at: Instant::now(),
                response: fresh.clone(),
            });
            return fresh;
        }

        if let Some(mut stale) = self
            .cache
            .read()
            .await
            .as_ref()
            .map(|cached| cached.response.clone())
        {
            stale.stale = true;
            stale.sources = fresh.sources;
            return stale;
        }

        fresh
    }

    async fn fresh_cache(&self) -> Option<NewsResponse> {
        self.cache
            .read()
            .await
            .as_ref()
            .filter(|cached| cached.fetched_at.elapsed() < CACHE_TTL)
            .map(|cached| cached.response.clone())
    }

    async fn fetch_all(&self) -> NewsResponse {
        let mut tasks = tokio::task::JoinSet::new();
        for source in FEEDS.iter().copied() {
            let client = self.client.clone();
            tasks.spawn(async move { fetch_source(client, source).await });
        }

        let mut items = Vec::new();
        let mut sources = Vec::with_capacity(FEEDS.len());
        while let Some(result) = tasks.join_next().await {
            match result {
                Ok((status, mut received)) => {
                    sources.push(status);
                    items.append(&mut received);
                }
                Err(error) => {
                    tracing::warn!(%error, "news feed task failed");
                }
            }
        }

        sources.sort_by(|left, right| left.name.cmp(&right.name));
        items.sort_by(|left, right| right.published_at.cmp(&left.published_at));

        let mut seen = HashSet::new();
        items.retain(|item| seen.insert(item.url.clone()));
        items.truncate(MAX_ITEMS);

        NewsResponse {
            items,
            sources,
            refreshed_at: Utc::now().to_rfc3339(),
            stale: false,
        }
    }
}

static NEWS_SERVICE: OnceLock<NewsService> = OnceLock::new();

fn service() -> &'static NewsService {
    NEWS_SERVICE.get_or_init(NewsService::new)
}

/// Public headlines from publisher RSS feeds. No authenticated user data.
pub async fn list() -> Json<NewsResponse> {
    Json(service().load().await)
}

async fn fetch_source(client: Client, source: FeedSource) -> (NewsSourceStatus, Vec<NewsItem>) {
    let result = async {
        let response = client
            .get(source.url)
            .header(
                ACCEPT,
                "application/rss+xml, application/xml, text/xml;q=0.9, */*;q=0.8",
            )
            .send()
            .await
            .map_err(|error| error.to_string())?
            .error_for_status()
            .map_err(|error| error.to_string())?;

        if response
            .content_length()
            .is_some_and(|length| length as usize > MAX_FEED_BYTES)
        {
            return Err("feed response exceeds size limit".to_string());
        }

        let bytes = response.bytes().await.map_err(|error| error.to_string())?;
        parse_feed(&bytes, source)
    }
    .await;

    match result {
        Ok(items) => {
            let count = items.len();
            (
                NewsSourceStatus {
                    name: source.name.to_string(),
                    lang: source.lang.to_string(),
                    available: true,
                    item_count: count,
                },
                items,
            )
        }
        Err(error) => {
            tracing::warn!(source = source.name, %error, "news source unavailable");
            (
                NewsSourceStatus {
                    name: source.name.to_string(),
                    lang: source.lang.to_string(),
                    available: false,
                    item_count: 0,
                },
                Vec::new(),
            )
        }
    }
}

fn parse_feed(body: &[u8], source: FeedSource) -> Result<Vec<NewsItem>, String> {
    if body.len() > MAX_FEED_BYTES {
        return Err("feed response exceeds size limit".to_string());
    }

    let channel = Channel::read_from(Cursor::new(body))
        .map_err(|error| format!("invalid RSS document: {error}"))?;

    let mut items = Vec::new();
    for item in channel.items() {
        let title = item.title().unwrap_or_default().trim();
        if title.is_empty() {
            continue;
        }
        let Some(url) = item.link().and_then(safe_link) else {
            continue;
        };
        let summary = item
            .description()
            .and_then(clean_summary)
            .filter(|value| !value.eq_ignore_ascii_case(title));

        items.push(NewsItem {
            title: title.to_string(),
            url,
            source: source.name.to_string(),
            lang: source.lang.to_string(),
            published_at: item.pub_date().and_then(parse_published),
            summary,
        });
    }
    Ok(items)
}

fn safe_link(raw: &str) -> Option<String> {
    let url = Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none() {
        return None;
    }
    Some(url.to_string())
}

fn clean_summary(raw: &str) -> Option<String> {
    let mut text = String::with_capacity(raw.len());
    let mut in_tag = false;
    for character in raw.chars() {
        match character {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(character),
            _ => {}
        }
    }

    let decoded = text
        .replace("&nbsp;", " ")
        .replace("&#160;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let compact = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    if compact.is_empty() {
        return None;
    }

    let mut chars = compact.chars();
    let shortened: String = chars.by_ref().take(360).collect();
    if chars.next().is_some() {
        Some(format!("{shortened}…"))
    } else {
        Some(shortened)
    }
}

fn parse_published(raw: &str) -> Option<String> {
    let mut normalized = raw.trim().to_string();
    for (zone, offset) in [
        (" BST", " +0100"),
        (" GMT", " +0000"),
        (" UTC", " +0000"),
        (" MSK", " +0300"),
        (" CET", " +0100"),
        (" CEST", " +0200"),
        (" EST", " -0500"),
        (" EDT", " -0400"),
    ] {
        if normalized.ends_with(zone) {
            normalized.truncate(normalized.len() - zone.len());
            normalized.push_str(offset);
            break;
        }
    }

    DateTime::parse_from_rfc2822(&normalized)
        .ok()
        .or_else(|| DateTime::parse_from_rfc3339(&normalized).ok())
        .map(|date| date.with_timezone(&Utc).to_rfc3339())
}

#[cfg(test)]
mod tests {
    use super::{FeedSource, clean_summary, parse_feed, parse_published, safe_link};

    const SOURCE: FeedSource = FeedSource {
        name: "Test Publisher",
        url: "https://example.test/rss.xml",
        lang: "en",
    };

    #[test]
    fn parses_real_rss_fields_and_preserves_provenance() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
            <rss version="2.0"><channel>
              <title>Publisher</title><link>https://example.test</link>
              <description>Football</description>
              <item>
                <title>Club announces a signing</title>
                <link>https://example.test/story/1</link>
                <description><![CDATA[<p>A new <b>forward</b> joins.</p>]]></description>
                <pubDate>Fri, 04 Dec 2026 12:30:00 GMT</pubDate>
              </item>
            </channel></rss>"#;
        let items = parse_feed(xml, SOURCE).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].source, "Test Publisher");
        assert_eq!(items[0].lang, "en");
        assert_eq!(items[0].title, "Club announces a signing");
        assert_eq!(items[0].summary.as_deref(), Some("A new forward joins."));
        assert!(
            items[0]
                .published_at
                .as_deref()
                .unwrap()
                .starts_with("2026-12-04T12:30:00")
        );
    }

    #[test]
    fn refuses_unsafe_or_unlinked_feed_entries() {
        assert!(safe_link("javascript:alert(1)").is_none());
        assert!(safe_link("data:text/html,hi").is_none());
        assert!(safe_link("https://example.test/safe").is_some());
        assert!(safe_link("http://example.test/safe").is_some());
    }

    #[test]
    fn removes_markup_and_decodes_common_entities() {
        assert_eq!(
            clean_summary("<p>Transfer &amp; contract&nbsp;news</p>").as_deref(),
            Some("Transfer & contract news")
        );
        assert_eq!(clean_summary("<p></p>"), None);
    }

    #[test]
    fn parses_named_publisher_timezones() {
        let date = parse_published("Sun, 16 Aug 2026 19:27:00 BST").unwrap();
        assert_eq!(date, "2026-08-16T18:27:00+00:00");
    }
}
