use crate::supabase::SupabaseRest;
use chrono::{DateTime, Duration, NaiveDateTime, Timelike, Utc};
use regex::Regex;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration as StdDuration;
use tokio::task::JoinSet;

const FETCH_TIMEOUT: StdDuration = StdDuration::from_secs(60);
const YOUTUBE_API: &str = "https://www.googleapis.com/youtube/v3";
const VK_API_VERSION: &str = "5.199";

#[derive(Clone)]
pub(crate) struct DigestCollector {
    db: SupabaseRest,
    feed_http: Client,
    api_http: Client,
    youtube_key: Option<Arc<str>>,
    vk_token: Option<Arc<str>>,
}

#[derive(Clone, Debug, Deserialize)]
struct Source {
    kind: String,
    name: String,
    #[serde(rename = "ref")]
    reference: String,
    lang: Option<String>,
    needs_key: bool,
    poll_group: Option<i16>,
}

#[derive(Clone, Debug, Deserialize)]
struct EspnArticle {
    headline: Option<String>,
    published: Option<String>,
    links: Option<EspnLinks>,
    images: Option<Vec<EspnImage>>,
    description: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct EspnLinks {
    web: Option<EspnWebLink>,
}
#[derive(Clone, Debug, Deserialize)]
struct EspnWebLink {
    href: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
struct EspnImage {
    url: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct PlaylistResponse {
    items: Option<Vec<PlaylistItem>>,
}
#[derive(Clone, Debug, Deserialize)]
struct PlaylistItem {
    snippet: Option<PlaylistSnippet>,
}
#[derive(Clone, Debug, Deserialize)]
struct PlaylistSnippet {
    title: Option<String>,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
    #[serde(rename = "resourceId")]
    resource_id: Option<PlaylistResource>,
    thumbnails: Option<BTreeMap<String, Thumbnail>>,
}
#[derive(Clone, Debug, Deserialize)]
struct PlaylistResource {
    #[serde(rename = "videoId")]
    video_id: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
struct Thumbnail {
    url: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
struct VideoStatsResponse {
    items: Option<Vec<VideoStats>>,
}
#[derive(Clone, Debug, Deserialize)]
struct VideoStats {
    id: String,
    statistics: Option<VideoStatistics>,
}
#[derive(Clone, Debug, Deserialize)]
struct VideoStatistics {
    #[serde(rename = "viewCount")]
    view_count: Option<String>,
    #[serde(rename = "likeCount")]
    like_count: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct RutubeResponse {
    results: Option<Vec<RutubeVideo>>,
}
#[derive(Clone, Debug, Deserialize)]
struct RutubeVideo {
    id: Option<String>,
    title: Option<String>,
    thumbnail_url: Option<String>,
    hits: Option<i64>,
    is_livestream: Option<bool>,
    is_on_air: Option<bool>,
    publication_ts: Option<String>,
    created_ts: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct VkEnvelope {
    response: Option<Value>,
    error: Option<VkError>,
}
#[derive(Clone, Debug, Deserialize)]
struct VkError {
    error_code: Option<i64>,
    error_msg: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
struct VkResolved {
    #[serde(rename = "type")]
    kind: Option<String>,
    object_id: Option<i64>,
}
#[derive(Clone, Debug, Deserialize)]
struct VkVideoResponse {
    items: Option<Vec<VkVideo>>,
}
#[derive(Clone, Debug, Deserialize)]
struct VkVideo {
    id: Option<i64>,
    owner_id: Option<i64>,
    title: Option<String>,
    date: Option<i64>,
    views: Option<i64>,
    likes: Option<Value>,
    image: Option<Vec<VkImage>>,
    live: Option<i64>,
    live_status: Option<String>,
}
#[derive(Clone, Debug, Deserialize)]
struct VkImage {
    url: Option<String>,
    width: Option<i64>,
}

#[derive(Clone, Debug, serde::Serialize)]
struct NewsRow {
    lang: String,
    source: String,
    title: String,
    url: String,
    published_at: String,
    image_url: Option<String>,
    description: Option<String>,
}
#[derive(Clone, Debug, serde::Serialize)]
struct ClipRow {
    video_id: String,
    title: String,
    channel: String,
    published_at: String,
    thumb_url: Option<String>,
    views: i64,
    likes: i64,
    watch_url: Option<String>,
    fetched_at: String,
}

#[derive(Clone, Debug)]
struct SourceResult<T> {
    source: String,
    kind: String,
    rows: Vec<T>,
}

impl DigestCollector {
    pub(crate) fn new(
        db: SupabaseRest,
        youtube_key: Option<&str>,
        vk_token: Option<&str>,
    ) -> Result<Self, String> {
        let feed_http = Client::builder()
            .timeout(FETCH_TIMEOUT)
            .redirect(reqwest::redirect::Policy::limited(5))
            .user_agent("sherlock-scholes/1.0 (+https://github.com/Aloews/sherlock-scholes-)")
            .build().map_err(|error| format!("digest feed HTTP client setup failed: {error}"))?;
        // Secrets are included in API query strings. Do not follow redirects
        // from the credential-bearing YouTube/VK endpoints.
        let api_http = Client::builder()
            .timeout(FETCH_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("SherlockScholesBot/1.0 (+https://github.com/Aloews/Sherlock)")
            .build().map_err(|error| format!("digest API HTTP client setup failed: {error}"))?;
        Ok(Self {
            db,
            feed_http,
            api_http,
            youtube_key: youtube_key.filter(|value| !value.trim().is_empty()).map(Arc::from),
            vk_token: vk_token.filter(|value| !value.trim().is_empty()).map(Arc::from),
        })
    }

    async fn get_sources(&self) -> Result<Vec<Source>, String> {
        let rows: Vec<Source> = self.db.select(
            "digest_source",
            &query(&[
                ("select", "kind,name,ref,lang,needs_key,poll_group".into()),
                ("enabled", "is.true".into()),
                ("order", "kind.asc,id.asc".into()),
                ("limit", "1000".into()),
            ]),
        ).await?;
        if rows.is_empty() {
            return Err("digest_source returned no enabled sources".into());
        }
        Ok(rows)
    }

    async fn fetch_feed_text(&self, url: &str) -> Option<String> {
        let parsed = reqwest::Url::parse(url).ok()?;
        if !matches!(parsed.scheme(), "https" | "http")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            tracing::warn!(url = %url, "digest source URL rejected");
            return None;
        }
        let response = match self.feed_http.get(parsed).send().await {
            Ok(response) => response,
            Err(error) => {
                tracing::warn!(error = %error, "digest source request failed");
                return None;
            }
        };
        if !response.status().is_success() {
            tracing::warn!(status = %response.status(), "digest source returned non-success");
            return None;
        }
        let content_type = response.headers().get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok()).map(str::to_owned);
        let bytes = match response.bytes().await {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::warn!(error = %error, "digest source response read failed");
                return None;
            }
        };
        Some(decode_body(&bytes, content_type.as_deref()))
    }

    async fn fetch_api_text(&self, url: reqwest::Url) -> Option<String> {
        let response = match self.api_http.get(url).send().await {
            Ok(response) => response,
            Err(_) => {
                // The URL may contain a YouTube API key or VK service token.
                // Never include reqwest's error string in logs because it can
                // include the full credential-bearing request URL.
                tracing::warn!("digest provider API request failed");
                return None;
            }
        };
        if !response.status().is_success() {
            tracing::warn!(status = %response.status(), "digest provider API returned non-success");
            return None;
        }
        response.text().await.ok()
    }

    async fn fetch_rss(&self, source: Source) -> SourceResult<NewsRow> {
        let rows = match self.fetch_feed_text(&source.reference).await {
            Some(body) => parse_rss(&body, source.lang.as_deref().unwrap_or("en"), &source.name),
            None => Vec::new(),
        };
        SourceResult { source: source.name, kind: source.kind, rows }
    }

    async fn fetch_espn_news(&self, source: Source) -> SourceResult<NewsRow> {
        let url = match reqwest::Url::parse(&format!(
            "https://site.api.espn.com/apis/site/v2/sports/soccer/{}/news",
            source.reference
        )) {
            Ok(url) => url,
            Err(_) => return SourceResult { source: source.name, kind: source.kind, rows: Vec::new() },
        };
        let Some(body) = self.fetch_api_text(url).await else {
            return SourceResult { source: source.name, kind: source.kind, rows: Vec::new() };
        };
        let articles = serde_json::from_str::<Value>(&body).ok()
            .and_then(|value| value.get("articles").cloned())
            .and_then(|value| serde_json::from_value::<Vec<EspnArticle>>(value).ok())
            .unwrap_or_default();
        let rows = articles.into_iter().filter_map(|article| {
            let url = article.links?.web?.href?;
            let title = strip_tags(article.headline.as_deref().unwrap_or(""));
            let published = normalize_date(Some(article.published.as_deref()?))?;
            if title.is_empty() || url.trim().is_empty() {
                return None;
            }
            Some(NewsRow {
                lang: source.lang.clone().unwrap_or_else(|| "en".into()),
                source: source.name.clone(),
                title,
                url,
                published_at: published,
                image_url: article.images.and_then(|images| images.into_iter().find_map(|image| image.url)),
                description: article.description.as_deref().map(strip_tags).filter(|text| !text.is_empty()),
            })
        }).collect();
        SourceResult { source: source.name, kind: source.kind, rows }
    }

    async fn fetch_youtube_channel(&self, source: Source) -> SourceResult<ClipRow> {
        let Some(key) = self.youtube_key.as_deref() else {
            let feed = format!(
                "https://www.youtube.com/feeds/videos.xml?channel_id={}",
                urlencoding::encode(&source.reference)
            );
            let rows = self.fetch_feed_text(&feed).await.map(|body| parse_atom(&body, &source.name))
                .unwrap_or_default();
            return SourceResult { source: source.name, kind: source.kind, rows };
        };
        if source.reference.len() < 3 {
            return SourceResult { source: source.name, kind: source.kind, rows: Vec::new() };
        }
        let uploads = format!("UU{}", &source.reference[2..]);
        let mut list_url = reqwest::Url::parse(&format!("{YOUTUBE_API}/playlistItems")).expect("static URL");
        list_url.query_pairs_mut()
            .append_pair("part", "snippet")
            .append_pair("playlistId", &uploads)
            .append_pair("maxResults", "20")
            .append_pair("key", key);
        let Some(body) = self.fetch_api_text(list_url).await else {
            return SourceResult { source: source.name, kind: source.kind, rows: Vec::new() };
        };
        let items = serde_json::from_str::<PlaylistResponse>(&body).ok()
            .and_then(|response| response.items).unwrap_or_default();
        let mut rows: Vec<ClipRow> = items.into_iter().filter_map(|item| {
            let snippet = item.snippet?;
            let id = snippet.resource_id?.video_id?;
            let published = normalize_date(Some(snippet.published_at.as_deref()?))?;
            let title = strip_tags(snippet.title.as_deref().unwrap_or(""));
            if title.is_empty() { return None; }
            let thumbs = snippet.thumbnails.unwrap_or_default();
            let thumb = ["high", "medium", "default"].iter().find_map(|key| {
                thumbs.get(*key).and_then(|thumb| thumb.url.clone())
            });
            Some(ClipRow {
                video_id: id,
                title,
                channel: source.name.clone(),
                published_at: published,
                thumb_url: thumb,
                views: 0,
                likes: 0,
                watch_url: None,
                fetched_at: Utc::now().to_rfc3339(),
            })
        }).collect();
        if !rows.is_empty() {
            let ids = rows.iter().map(|row| row.video_id.as_str()).collect::<Vec<_>>().join(",");
            let mut stats_url = reqwest::Url::parse(&format!("{YOUTUBE_API}/videos")).expect("static URL");
            stats_url.query_pairs_mut()
                .append_pair("part", "statistics")
                .append_pair("id", &ids)
                .append_pair("key", key);
            if let Some(stats_body) = self.fetch_api_text(stats_url).await {
                if let Ok(stats) = serde_json::from_str::<VideoStatsResponse>(&stats_body) {
                    let by_id: BTreeMap<String, VideoStatistics> = stats.items.unwrap_or_default()
                        .into_iter().filter_map(|item| item.statistics.map(|value| (item.id, value)))
                        .collect();
                    for row in &mut rows {
                        if let Some(value) = by_id.get(&row.video_id) {
                            row.views = value.view_count.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0);
                            row.likes = value.like_count.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0);
                        }
                    }
                }
            }
        }
        SourceResult { source: source.name, kind: source.kind, rows }
    }

    async fn fetch_rutube_channel(&self, source: Source) -> SourceResult<ClipRow> {
        let url = format!("https://rutube.ru/api/video/person/{}/", urlencoding::encode(&source.reference));
        let items = self.fetch_feed_text(&url).await
            .and_then(|body| serde_json::from_str::<RutubeResponse>(&body).ok())
            .and_then(|response| response.results).unwrap_or_default();
        let rows = items.into_iter().filter_map(|item| {
            let id = item.id?.to_ascii_lowercase();
            if id.len() != 32 || !id.chars().all(|ch| ch.is_ascii_hexdigit())
                || item.is_livestream == Some(true) || item.is_on_air == Some(true)
            {
                return None;
            }
            let timestamp = item.publication_ts.or(item.created_ts)?;
            let published_at = normalize_date(Some(&timestamp))
                .or_else(|| normalize_date(Some(&format!("{timestamp}+03:00"))))?;
            let title = strip_tags(item.title.as_deref().unwrap_or(""));
            if title.is_empty() { return None; }
            Some(ClipRow {
                video_id: id.clone(),
                title,
                channel: source.name.clone(),
                published_at,
                thumb_url: item.thumbnail_url,
                views: item.hits.unwrap_or(0),
                likes: 0,
                watch_url: Some(format!("https://rutube.ru/video/{id}/")),
                fetched_at: Utc::now().to_rfc3339(),
            })
        }).collect();
        SourceResult { source: source.name, kind: source.kind, rows }
    }

    async fn vk_call(&self, method: &str, params: &[(&str, String)]) -> Result<Value, String> {
        let token = self.vk_token.as_deref()
            .ok_or_else(|| "VK_SERVICE_TOKEN is not configured".to_owned())?;
        let mut url = reqwest::Url::parse(&format!("https://api.vk.com/method/{method}"))
            .map_err(|error| error.to_string())?;
        {
            let mut query = url.query_pairs_mut();
            for (key, value) in params {
                query.append_pair(key, value);
            }
            query.append_pair("access_token", token);
            query.append_pair("v", VK_API_VERSION);
        }
        let Some(body) = self.fetch_api_text(url).await else {
            return Err("VK API returned no response".into());
        };
        let envelope = serde_json::from_str::<VkEnvelope>(&body)
            .map_err(|_| "VK API returned invalid JSON".to_owned())?;
        if let Some(error) = envelope.error {
            return Err(format!(
                "VK API error {}: {}",
                error.error_code.unwrap_or_default(),
                error.error_msg.unwrap_or_default().chars().take(120).collect::<String>()
            ));
        }
        envelope.response.ok_or_else(|| "VK API response field is missing".into())
    }

    async fn fetch_vk_channel(&self, source: Source) -> SourceResult<ClipRow> {
        let Some(_token) = self.vk_token.as_deref() else {
            return SourceResult { source: source.name, kind: source.kind, rows: Vec::new() };
        };
        let resolved = self.vk_call("utils.resolveScreenName", &[
            ("screen_name", source.reference.clone()),
        ]).await;
        let Ok(resolved) = resolved else {
            return SourceResult { source: source.name, kind: source.kind, rows: Vec::new() };
        };
        let info = serde_json::from_value::<VkResolved>(resolved).ok();
        let Some(info) = info else { return SourceResult { source: source.name, kind: source.kind, rows: Vec::new() } };
        let Some(object_id) = info.object_id.filter(|value| *value > 0) else {
            return SourceResult { source: source.name, kind: source.kind, rows: Vec::new() };
        };
        let owner_id = if info.kind.as_deref() == Some("group") { -object_id } else { object_id };
        let videos = self.vk_call("video.get", &[
            ("owner_id", owner_id.to_string()),
            ("count", "30".into()),
            ("extended", "0".into()),
        ]).await;
        let Ok(videos) = videos else {
            return SourceResult { source: source.name, kind: source.kind, rows: Vec::new() };
        };
        let items = serde_json::from_value::<VkVideoResponse>(videos)
            .ok().and_then(|response| response.items).unwrap_or_default();
        let rows = items.into_iter().filter_map(|item| {
            let id = item.id.filter(|value| *value > 0)?;
            let owner = item.owner_id.unwrap_or(owner_id);
            if owner == 0 || item.live == Some(1)
                || item.live_status.as_deref().is_some_and(|status| status != "finished")
            {
                return None;
            }
            let title = strip_tags(item.title.as_deref().unwrap_or(""));
            let timestamp = item.date.filter(|value| *value > 0)?;
            if title.is_empty() { return None; }
            let mut images = item.image.unwrap_or_default();
            images.sort_by_key(|image| -image.width.unwrap_or(0));
            let thumb = images.into_iter().find_map(|image| image.url);
            let likes = item.likes.and_then(|value| {
                value.as_i64().or_else(|| value.get("count").and_then(Value::as_i64))
            }).unwrap_or(0);
            Some(ClipRow {
                video_id: format!("vk{owner}_{id}"),
                title,
                channel: source.name.clone(),
                published_at: DateTime::<Utc>::from_timestamp(timestamp, 0)?.to_rfc3339(),
                thumb_url: thumb,
                views: item.views.unwrap_or(0),
                likes,
                watch_url: Some(format!("https://vkvideo.ru/video{owner}_{id}")),
                fetched_at: Utc::now().to_rfc3339(),
            })
        }).collect();
        SourceResult { source: source.name, kind: source.kind, rows }
    }

    pub(crate) async fn collect(&self) -> Result<Value, String> {
        let sources = self.get_sources().await?;
        let feeds: Vec<_> = sources.iter().filter(|source| source.kind == "feed").cloned().collect();
        let espn_sources: Vec<_> = sources.iter().filter(|source| source.kind == "espn_news").cloned().collect();
        let rutube_sources: Vec<_> = sources.iter().filter(|source| source.kind == "rutube").cloned().collect();
        let vk_sources: Vec<_> = sources.iter().filter(|source| source.kind == "vk" && self.vk_token.is_some()).cloned().collect();

        let group = (Utc::now().minute() / 10) as i16 + 1;
        let channels: Vec<_> = sources.iter().filter(|source| {
            source.kind == "channel"
                && (!source.needs_key || self.youtube_key.is_some())
                && (source.poll_group.unwrap_or(0) == 0 || source.poll_group == Some(group))
        }).cloned().collect();
        let want_clips = self.youtube_key.is_some() || Utc::now().minute() < 20;

        let mut news_jobs = JoinSet::new();
        for source in feeds {
            let this = self.clone();
            news_jobs.spawn(async move { this.fetch_rss(source).await });
        }
        for source in espn_sources {
            let this = self.clone();
            news_jobs.spawn(async move { this.fetch_espn_news(source).await });
        }
        let mut news_results = Vec::new();
        while let Some(joined) = news_jobs.join_next().await {
            if let Ok(result) = joined {
                news_results.push(result);
            }
        }

        let mut clip_jobs = JoinSet::new();
        for source in channels.iter().cloned() {
            if !want_clips { break; }
            let this = self.clone();
            clip_jobs.spawn(async move { this.fetch_youtube_channel(source).await });
        }
        for source in rutube_sources.iter().cloned() {
            let this = self.clone();
            clip_jobs.spawn(async move { this.fetch_rutube_channel(source).await });
        }
        for source in vk_sources.iter().cloned() {
            let this = self.clone();
            clip_jobs.spawn(async move { this.fetch_vk_channel(source).await });
        }
        let mut clip_results = Vec::new();
        while let Some(joined) = clip_jobs.join_next().await {
            if let Ok(result) = joined {
                clip_results.push(result);
            }
        }

        let fresh_news = unique_news(
            news_results.iter().flat_map(|result| result.rows.clone()).collect()
        );
        let all_clips = unique_clips(
            clip_results.iter().flat_map(|result| result.rows.clone()).collect()
        );

        let inserted_news = if fresh_news.is_empty() {
            0
        } else {
            self.db.insert_ignore(
                "news_items",
                &query(&[("on_conflict", "url".into())]),
                &serde_json::to_value(&fresh_news).map_err(|error| error.to_string())?,
            ).await?.as_array().map(Vec::len).unwrap_or(0)
        };

        let upserted_clips = if all_clips.is_empty() {
            0
        } else {
            self.db.upsert(
                "goal_clips",
                &query(&[("on_conflict", "video_id".into())]),
                &serde_json::to_value(&all_clips).map_err(|error| error.to_string())?,
            ).await?.as_array().map(Vec::len).unwrap_or(0)
        };

        if let Err(error) = self.db.rpc::<Value>("prune_digest", &json!({})).await {
            tracing::warn!(error = %error, "digest retention prune failed");
        }

        let feeds_silent: Vec<String> = news_results.iter()
            .filter(|result| result.kind == "feed" && result.rows.is_empty())
            .map(|result| result.source.clone())
            .collect();
        let espn_silent: Vec<String> = news_results.iter()
            .filter(|result| result.kind == "espn_news" && result.rows.is_empty())
            .map(|result| result.source.clone())
            .collect();
        let channels_silent: Vec<String> = if want_clips {
            clip_results.iter().filter(|result| result.kind == "channel" && result.rows.is_empty())
                .map(|result| result.source.clone()).collect()
        } else {
            Vec::new()
        };

        Ok(json!({
            "news_seen": fresh_news.len(),
            "news_new": inserted_news,
            "clips_seen": all_clips.len(),
            "clips_new": upserted_clips,
            "local_ai_enrichment": "pending_worker_scan",
            "sources": {
                "feeds": news_results.iter().filter(|result| result.kind == "feed").count(),
                "channels": channels.len(),
                "espn": news_results.iter().filter(|result| result.kind == "espn_news").count(),
                "rutube": rutube_sources.len(),
                "vk": vk_sources.len(),
            },
            "feeds_silent": feeds_silent,
            "espn_silent": espn_silent,
            "channels_silent": channels_silent,
            "clips_source": if self.youtube_key.is_some() { "api" } else { "atom" },
            "clips_skipped": !want_clips,
            "vk_configured": self.vk_token.is_some(),
            "rutube_silent": clip_results.iter().filter(|result| result.kind == "rutube" && result.rows.is_empty()).map(|result| result.source.clone()).collect::<Vec<_>>(),
            "vk_silent": clip_results.iter().filter(|result| result.kind == "vk" && result.rows.is_empty()).map(|result| result.source.clone()).collect::<Vec<_>>(),
        }))
    }
}

fn query(items: &[(&str, String)]) -> Vec<(String, String)> {
    items.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
}

fn decode_body(bytes: &[u8], content_type: Option<&str>) -> String {
    let header_charset = content_type.and_then(|value| {
        Regex::new(r#"(?i)charset=["']?([\w-]+)"#).ok()
            .and_then(|pattern| pattern.captures(value))
            .and_then(|captures| captures.get(1))
            .map(|value| value.as_str().to_owned())
    });
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(200)]);
    let xml_charset = Regex::new(r#"(?i)encoding=["']([\w-]+)["']"#).ok()
        .and_then(|pattern| pattern.captures(&head))
        .and_then(|captures| captures.get(1))
        .map(|value| value.as_str().to_owned());
    let label = header_charset.or(xml_charset).unwrap_or_else(|| "utf-8".into());
    let (decoded, _, had_errors) = encoding_rs::Encoding::for_label(label.as_bytes())
        .unwrap_or(encoding_rs::UTF_8)
        .decode(bytes);
    if had_errors {
        tracing::warn!(charset = %label, "digest source required replacement decoding");
    }
    decoded.into_owned()
}

fn extract_tag(block: &str, name: &str) -> Option<String> {
    let pattern = format!(r"(?is)<{0}\b[^>]*>(.*?)</{0}\s*>", regex::escape(name));
    let regex = Regex::new(&pattern).ok()?;
    let raw = regex.captures(block)?.get(1)?.as_str().trim().to_owned();
    Some(raw)
}

fn decode_entities(value: &str) -> String {
    let mut output = value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");
    let numeric = Regex::new(r"&#(x[0-9a-fA-F]+|[0-9]+);").expect("static regex");
    output = numeric.replace_all(&output, |captures: &regex::Captures<'_>| {
        let raw = captures.get(1).map(|value| value.as_str()).unwrap_or("");
        let value = if let Some(hex) = raw.strip_prefix('x') {
            u32::from_str_radix(hex, 16).ok()
        } else {
            raw.parse::<u32>().ok()
        };
        value.and_then(char::from_u32).unwrap_or('\u{FFFD}').to_string()
    }).into_owned();
    output
}

fn strip_tags(value: &str) -> String {
    let cdata = Regex::new(r"(?is)<!\[CDATA\[(.*?)\]\]>").expect("static regex");
    let unwrapped = cdata.replace_all(value, "$1");
    let tags = Regex::new(r"(?s)<[^>]*>").expect("static regex");
    let plain = tags.replace_all(&unwrapped, " ");
    let text = decode_entities(&plain);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_date(value: Option<&str>) -> Option<String> {
    let raw = value?.trim();
    if let Ok(date) = DateTime::parse_from_rfc3339(raw) {
        return Some(date.with_timezone(&Utc).to_rfc3339());
    }
    if let Ok(date) = DateTime::parse_from_rfc2822(raw) {
        return Some(date.with_timezone(&Utc).to_rfc3339());
    }
    const ZONES: &[(&str, &str)] = &[
        ("BST", "+0100"), ("WET", "+0000"), ("WEST", "+0100"),
        ("CET", "+0100"), ("CEST", "+0200"), ("EET", "+0200"),
        ("EEST", "+0300"), ("MSK", "+0300"), ("BRT", "-0300"),
        ("JST", "+0900"), ("AEST", "+1000"), ("AEDT", "+1100"),
    ];
    let mut patched = raw.to_owned();
    for (zone, offset) in ZONES {
        if raw.ends_with(zone) {
            patched = format!("{} {}", raw.trim_end_matches(zone).trim_end(), offset);
            break;
        }
    }
    if let Ok(date) = DateTime::parse_from_rfc2822(&patched) {
        return Some(date.with_timezone(&Utc).to_rfc3339());
    }
    if let Ok(naive) = NaiveDateTime::parse_from_str(raw, "%Y-%m-%dT%H:%M:%S") {
        return Some(naive.and_utc().to_rfc3339());
    }
    None
}

fn parse_rss(xml: &str, lang: &str, source: &str) -> Vec<NewsRow> {
    let items = Regex::new(r"(?is)<item\b[\s>].*?</item>").expect("static regex");
    items.find_iter(xml).filter_map(|item| {
        let block = item.as_str();
        let title = strip_tags(&extract_tag(block, "title")?);
        let url = decode_entities(&extract_tag(block, "link")?);
        let date = extract_tag(block, "pubDate").or_else(|| extract_tag(block, "dc:date"));
        let published_at = match date.as_deref() {
            Some(value) => normalize_date(Some(value))?,
            None => Utc::now().to_rfc3339(),
        };
        if title.is_empty() || url.trim().is_empty() { return None; }
        let image_regex = Regex::new(r#"(?is)<(?:enclosure|media:(?:content|thumbnail))[^>]+url=["']([^"']+)["']"#).expect("static regex");
        let image_url = image_regex.captures(block).and_then(|captures| captures.get(1)).map(|value| decode_entities(value.as_str()));
        let description = extract_tag(block, "description")
            .or_else(|| extract_tag(block, "content:encoded"))
            .map(|value| strip_tags(&value))
            .filter(|value| !value.is_empty());
        Some(NewsRow {
            lang: lang.to_owned(),
            source: source.to_owned(),
            title,
            url,
            published_at,
            image_url,
            description,
        })
    }).collect()
}

fn parse_atom(xml: &str, channel: &str) -> Vec<ClipRow> {
    let entries = Regex::new(r"(?is)<entry\b[\s>].*?</entry>").expect("static regex");
    entries.find_iter(xml).filter_map(|entry| {
        let block = entry.as_str();
        let id = extract_tag(block, "yt:videoId")?;
        let title = strip_tags(&extract_tag(block, "title")?);
        let published_at = normalize_date(extract_tag(block, "published").as_deref())?;
        if title.is_empty() { return None; }
        let thumb_regex = Regex::new(r#"(?is)<media:thumbnail[^>]+url=["']([^"']+)["']"#).expect("static regex");
        let thumb_url = thumb_regex.captures(block).and_then(|capture| capture.get(1)).map(|value| decode_entities(value.as_str()));
        let views_regex = Regex::new(r#"(?is)<media:statistics[^>]+views=["'](\d+)["']"#).expect("static regex");
        let likes_regex = Regex::new(r#"(?is)<media:starRating[^>]+count=["'](\d+)["']"#).expect("static regex");
        Some(ClipRow {
            video_id: id,
            title,
            channel: channel.to_owned(),
            published_at,
            thumb_url,
            views: views_regex.captures(block).and_then(|m| m.get(1)).and_then(|m| m.as_str().parse().ok()).unwrap_or(0),
            likes: likes_regex.captures(block).and_then(|m| m.get(1)).and_then(|m| m.as_str().parse().ok()).unwrap_or(0),
            watch_url: None,
            fetched_at: Utc::now().to_rfc3339(),
        })
    }).collect()
}

fn unique_news(rows: Vec<NewsRow>) -> Vec<NewsRow> {
    let floor = Utc::now() - Duration::hours(24);
    let mut seen = HashSet::new();
    rows.into_iter().filter(|row| {
        let fresh = DateTime::parse_from_rfc3339(&row.published_at)
            .map(|date| date.with_timezone(&Utc) > floor).unwrap_or(false);
        fresh && seen.insert(row.url.clone())
    }).collect()
}

fn unique_clips(rows: Vec<ClipRow>) -> Vec<ClipRow> {
    let mut seen = HashSet::new();
    rows.into_iter().filter(|row| seen.insert(row.video_id.clone())).collect()
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rss_parser_unwraps_cdata_decodes_entities_and_preserves_source_fields() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <rss><channel><item>
              <title><![CDATA[Champions League: <b>Arsenal</b> win &amp; advance]]></title>
              <link>https://example.com/story?a=1&amp;b=2</link>
              <pubDate>Sun, 06 Dec 2026 10:30:00 GMT</pubDate>
              <description><![CDATA[<p>First line &amp; more.</p>]]></description>
              <enclosure url="https://cdn.example.com/image.jpg" type="image/jpeg"/>
            </item></channel></rss>"#;
        let rows = parse_rss(xml, "en", "Test source");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "Champions League: Arsenal win & advance");
        assert_eq!(rows[0].url, "https://example.com/story?a=1&b=2");
        assert_eq!(rows[0].description.as_deref(), Some("First line & more."));
        assert_eq!(rows[0].image_url.as_deref(), Some("https://cdn.example.com/image.jpg"));
        assert_eq!(rows[0].published_at, "2026-12-06T10:30:00+00:00");
    }

    #[test]
    fn rss_parser_does_not_invent_current_dates_for_invalid_source_dates() {
        let xml = r#"<rss><channel><item><title>News</title><link>https://example.com/1</link><pubDate>not a date</pubDate></item></channel></rss>"#;
        assert!(parse_rss(xml, "en", "Test").is_empty());
    }

    #[test]
    fn youtube_atom_parser_extracts_video_identity_metrics_and_date() {
        let xml = r#"<feed>
          <entry>
            <yt:videoId>Video_123</yt:videoId>
            <title><![CDATA[Match review &amp; analysis]]></title>
            <published>2026-12-06T10:00:00+00:00</published>
            <media:group>
              <media:thumbnail url="https://i.ytimg.com/vi/Video_123/hqdefault.jpg"/>
              <media:community>
                <media:starRating count="20"/>
                <media:statistics views="1500"/>
              </media:community>
            </media:group>
          </entry>
        </feed>"#;
        let rows = parse_atom(xml, "Test channel");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].video_id, "Video_123");
        assert_eq!(rows[0].title, "Match review & analysis");
        assert_eq!(rows[0].views, 1500);
        assert_eq!(rows[0].likes, 20);
    }

    #[test]
    fn digest_news_and_clips_are_deduplicated_by_source_identity() {
        let news = NewsRow {
            lang: "en".into(),
            source: "Test".into(),
            title: "Headline".into(),
            url: "https://example.com/news".into(),
            published_at: Utc::now().to_rfc3339(),
            image_url: None,
            description: None,
        };
        assert_eq!(unique_news(vec![news.clone(), news]).len(), 1);

        let clip = ClipRow {
            video_id: "video-1".into(),
            title: "Clip".into(),
            channel: "Test".into(),
            published_at: Utc::now().to_rfc3339(),
            thumb_url: None,
            views: 0,
            likes: 0,
            watch_url: None,
            fetched_at: Utc::now().to_rfc3339(),
        };
        assert_eq!(unique_clips(vec![clip.clone(), clip]).len(), 1);
    }

    #[test]
    fn source_date_parsing_respects_moscow_explicit_offset() {
        assert_eq!(
            normalize_date(Some("2026-09-08T10:49:45+03:00")).as_deref(),
            Some("2026-09-08T07:49:45+00:00")
        );
        assert_eq!(
            normalize_date(Some("2026-09-08T10:49:45")).as_deref(),
            Some("2026-09-08T10:49:45+00:00")
        );
    }
}
