use chrono::NaiveDate;
use reqwest::{Client, StatusCode};
use scraper::{Html, Selector};
use serde::Serialize;
use std::time::Duration;

const BASE: &str = "https://en.soccerwiki.org";
const USER_AGENT: &str = "SherlockScholesBot/1.0 (+https://github.com/Aloews/Sherlock)";

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Country {
    pub code: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct Club {
    pub club_id: u64,
    pub name: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SquadPlayer {
    pub pid: u64,
    pub name: String,
    pub shirt_number: Option<u32>,
    pub position: Option<String>,
    pub age: Option<u32>,
    pub rating: Option<u32>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq, Default)]
pub struct PlayerDetail {
    pub pid: u64,
    pub full_name: Option<String>,
    pub born_on: Option<String>,
    pub nation: Option<String>,
    pub nation_code: Option<String>,
    pub height_cm: Option<u32>,
    pub weight_kg: Option<u32>,
    pub foot: Option<String>,
    pub position_desc: Option<String>,
    pub photo_url: Option<String>,
}

fn selector(value: &str) -> Selector {
    Selector::parse(value).expect("static CSS selector is valid")
}

fn text_content(value: scraper::ElementRef<'_>) -> String {
    value.text().collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ")
}

fn first_integer(value: &str) -> Option<u32> {
    let digits: String = value.chars().skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() { return None; }
    digits.parse::<u32>().ok().filter(|n| *n <= 100_000)
}

fn country_code_from_href(href: &str) -> Option<String> {
    let value = href.split("countryId=").nth(1)?.split('&').next()?.trim();
    if value.len() < 2 || value.len() > 8 || !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some(value.to_ascii_uppercase())
}

pub fn parse_countries(html: &str) -> Vec<Country> {
    let document = Html::parse_document(html);
    let links = selector(r#"a[href*="country.php?countryId="]"#);
    let mut seen = std::collections::BTreeSet::new();
    let mut rows = Vec::new();
    for link in document.select(&links) {
        let Some(href) = link.value().attr("href") else { continue };
        let Some(code) = country_code_from_href(href) else { continue };
        let name = text_content(link);
        if name.is_empty() || !seen.insert(code.clone()) { continue; }
        rows.push(Country { code, name });
    }
    rows
}

pub fn parse_clubs(html: &str) -> Vec<Club> {
    let document = Html::parse_document(html);
    let links = selector(r#"a[href*="squad.php?clubid="]"#);
    let mut seen = std::collections::BTreeSet::new();
    let mut rows = Vec::new();
    for link in document.select(&links) {
        let Some(href) = link.value().attr("href") else { continue };
        let Some(raw_id) = href.split("clubid=").nth(1).and_then(|v| v.split('&').next()) else { continue };
        let Ok(club_id) = raw_id.parse::<u64>() else { continue };
        let name = text_content(link);
        if name.is_empty() || !seen.insert(club_id) { continue; }
        rows.push(Club { club_id, name });
    }
    rows
}

/// Parse the measured seven-column SoccerWiki squad row. Unknown layouts are skipped.
pub fn parse_squad(html: &str) -> Vec<SquadPlayer> {
    let document = Html::parse_document(html);
    let rows = selector("tr");
    let cells = selector("td");
    let links = selector(r#"a[href*="player.php?pid="]"#);
    let mut seen = std::collections::BTreeSet::new();
    let mut players = Vec::new();

    for row in document.select(&rows) {
        let Some(link) = row.select(&links).next() else { continue };
        let Some(href) = link.value().attr("href") else { continue };
        let Some(raw_pid) = href.split("pid=").nth(1).and_then(|v| v.split('&').next()) else { continue };
        let Ok(pid) = raw_pid.parse::<u64>() else { continue };
        if !seen.insert(pid) { continue; }

        let columns: Vec<String> = row.select(&cells).map(text_content).collect();
        // SoccerWiki's observed roster layout: number, blank, flag, name,
        // position, age, rating. Do not guess if the provider changes it.
        if columns.len() < 7 { continue; }
        let name = columns[3].trim().to_owned();
        if name.is_empty() { continue; }
        players.push(SquadPlayer {
            pid,
            name,
            shirt_number: first_integer(&columns[0]),
            position: non_unknown(&columns[4]),
            age: first_integer(&columns[5]),
            rating: first_integer(&columns[6]),
        });
    }
    players
}

fn non_unknown(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || ["unknown", "n/a", "-", "none"].iter().any(|v| value.eq_ignore_ascii_case(v)) {
        None
    } else {
        Some(value.to_owned())
    }
}

fn parse_birth_date(value: &str) -> Option<String> {
    let inside = value.split_once('(')?.1.split_once(')')?.0.trim();
    let mut parts = inside.split_whitespace();
    let month = match parts.next()?.trim() {
        "Jan" => 1, "Feb" => 2, "Mar" => 3, "Apr" => 4,
        "May" => 5, "Jun" => 6, "Jul" => 7, "Aug" => 8,
        "Sep" => 9, "Oct" => 10, "Nov" => 11, "Dec" => 12,
        _ => return None,
    };
    let day = parts.next()?.trim_end_matches(',').parse::<u32>().ok()?;
    let year = parts.next()?.parse::<i32>().ok()?;
    if !(1900..=2020).contains(&year) { return None; }
    NaiveDate::from_ymd_opt(year, month, day).map(|d| d.format("%Y-%m-%d").to_string())
}

pub fn parse_player_detail(pid: u64, html: &str) -> PlayerDetail {
    let document = Html::parse_document(html);
    let paragraphs = selector("p.player-info-subtitle");
    let label_selector = selector("span.text-dark");
    let mut facts = std::collections::BTreeMap::<String, String>::new();

    for paragraph in document.select(&paragraphs) {
        let Some(label_node) = paragraph.select(&label_selector).next() else { continue };
        let label = text_content(label_node).trim().trim_end_matches(':').to_ascii_lowercase();
        let full = text_content(paragraph);
        let value = full.strip_prefix(text_content(label_node).as_str())
            .unwrap_or(&full).trim().trim_start_matches(':').trim().to_owned();
        if !label.is_empty() { facts.entry(label).or_insert(value); }
    }

    let fact = |keys: &[&str]| -> Option<String> {
        keys.iter().find_map(|key| facts.get(*key).cloned()).and_then(|v| non_unknown(&v))
    };

    let nation_raw = fact(&["nation", "nationality"]);
    let nation_code = document.select(&selector(r#"a[href*="country.php?countryId="]"#))
        .filter_map(|a| a.value().attr("href"))
        .find_map(country_code_from_href);

    let image_selector = selector(".player-img img");
    let photo_url = document.select(&image_selector).find_map(|img| {
        let value = img.value().attr("data-src").or_else(|| img.value().attr("src"))?.trim();
        if value.is_empty() || value.contains("missing_player") || value.contains("spacer.gif") {
            return None;
        }
        let url = if value.starts_with("//") { format!("https:{value}") }
            else if value.starts_with('/') { format!("{BASE}{value}") }
            else { value.to_owned() };
        let parsed = reqwest::Url::parse(&url).ok()?;
        if parsed.scheme() == "https" && parsed.host_str() == Some("cdn.soccerwiki.org") {
            Some(url)
        } else { None }
    });

    let age = fact(&["age", "date of birth", "born"]).unwrap_or_default();
    let height = fact(&["height (cm)", "height"]).as_deref().and_then(first_integer).filter(|v| (140..=220).contains(v));
    let weight = fact(&["weight (kg)", "weight"]).as_deref().and_then(first_integer).filter(|v| (40..=140).contains(v));
    let foot = fact(&["preferred foot", "foot"]);
    let position_desc = fact(&["position desc", "position description"]);

    PlayerDetail {
        pid,
        full_name: fact(&["full name"]),
        born_on: parse_birth_date(&age),
        nation: nation_raw,
        nation_code,
        height_cm: height,
        weight_kg: weight,
        foot,
        position_desc,
        photo_url,
    }
}

#[derive(Clone)]
pub struct SoccerWikiClient {
    client: Client,
}

impl SoccerWikiClient {
    pub fn new(contact: Option<&str>) -> Result<Self, String> {
        let contact = contact.filter(|v| !v.trim().is_empty()).unwrap_or("https://github.com/Aloews/Sherlock");
        let client = Client::builder()
            .user_agent(format!("{USER_AGENT} ({contact})"))
            .timeout(Duration::from_secs(60))
            .build().map_err(|e| e.to_string())?;
        Ok(Self { client })
    }

    async fn get_page(&self, url: &str) -> Result<Option<String>, String> {
        for attempt in 0..3 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            match self.client.get(url).header("Accept-Language", "en").send().await {
                Ok(response) if response.status() == StatusCode::NOT_FOUND => return Ok(None),
                Ok(response) if response.status().is_success() => {
                    return response.text().await.map(Some).map_err(|e| e.to_string());
                }
                Ok(response) if response.status().is_client_error() && response.status() != StatusCode::TOO_MANY_REQUESTS => {
                    return Err(format!("SoccerWiki returned HTTP {}", response.status()));
                }
                Ok(response) => {
                    if attempt == 2 { return Err(format!("SoccerWiki returned HTTP {}", response.status())); }
                }
                Err(error) if attempt == 2 => return Err(format!("SoccerWiki request failed: {error}")),
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_secs(3 * (attempt + 1))).await;
        }
        Err("SoccerWiki retry budget exhausted".into())
    }

    pub async fn countries(&self) -> Result<Vec<Country>, String> {
        let page = self.get_page(&format!("{BASE}/country.php")).await?
            .ok_or_else(|| "SoccerWiki country index returned 404".to_owned())?;
        let rows = parse_countries(&page);
        if rows.is_empty() { return Err("SoccerWiki country index parsed zero rows; refusing to treat it as empty".into()); }
        Ok(rows)
    }

    pub async fn clubs(&self, country_code: &str) -> Result<Vec<Club>, String> {
        let code = country_code.trim().to_ascii_uppercase();
        if code.len() < 2 || code.len() > 8 || !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err("invalid SoccerWiki country code".into());
        }
        let page = self.get_page(&format!("{BASE}/country.php?countryId={code}")).await?
            .ok_or_else(|| format!("SoccerWiki country page {code} returned 404"))?;
        let rows = parse_clubs(&page);
        if rows.is_empty() { return Err(format!("SoccerWiki country {code} parsed zero clubs; verify the page layout before advancing the crawl cursor")); }
        Ok(rows)
    }

    pub async fn squad(&self, club_id: u64) -> Result<Vec<SquadPlayer>, String> {
        if club_id == 0 { return Err("club id must be positive".into()); }
        let page = self.get_page(&format!("{BASE}/squad.php?clubid={club_id}")).await?
            .ok_or_else(|| format!("SoccerWiki club {club_id} returned 404"))?;
        let rows = parse_squad(&page);
        if rows.is_empty() { return Err(format!("SoccerWiki club {club_id} parsed zero players; layout change or genuinely empty squad must be inspected")); }
        Ok(rows)
    }

    pub async fn player_detail(&self, pid: u64) -> Result<Option<PlayerDetail>, String> {
        if pid == 0 { return Err("player id must be positive".into()); }
        let Some(page) = self.get_page(&format!("{BASE}/player.php?pid={pid}")).await? else { return Ok(None) };
        let detail = parse_player_detail(pid, &page);
        if detail.full_name.is_none() && detail.born_on.is_none() && detail.height_cm.is_none() && detail.photo_url.is_none() {
            return Err(format!("SoccerWiki player {pid} returned a page without usable profile fields"));
        }
        Ok(Some(detail))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_country_and_club_links_without_duplicates() {
        let countries = parse_countries(r#"<a href="/country.php?countryId=ENG">England</a><a href="/country.php?countryId=ENG">England</a>"#);
        assert_eq!(countries, vec![Country { code: "ENG".into(), name: "England".into() }]);
        let clubs = parse_clubs(r#"<a href="/squad.php?clubid=1">Arsenal</a><a href="/squad.php?clubid=1">Arsenal FC</a>"#);
        assert_eq!(clubs.len(), 1);
        assert_eq!(clubs[0].club_id, 1);
    }

    #[test]
    fn parses_measured_seven_column_roster_contract() {
        let html = r#"<table><tr><td>7</td><td></td><td><img></td><td><a href="/player.php?pid=147713">Player One</a></td><td>D,DM</td><td>25</td><td>68</td></tr></table>"#;
        let players = parse_squad(html);
        assert_eq!(players.len(), 1);
        assert_eq!(players[0].pid, 147713);
        assert_eq!(players[0].name, "Player One");
        assert_eq!(players[0].shirt_number, Some(7));
        assert_eq!(players[0].rating, Some(68));
    }

    #[test]
    fn profile_parser_preserves_missing_values_and_real_birth_date() {
        let html = r#"
          <p class="player-info-subtitle"><span class="text-dark">Full Name:</span> Angelo Chaves</p>
          <p class="player-info-subtitle"><span class="text-dark">Age:</span> 25 (Feb 10, 2001)</p>
          <p class="player-info-subtitle"><span class="text-dark">Height (cm):</span> 182</p>
          <p class="player-info-subtitle"><span class="text-dark">Weight (kg):</span> 81</p>
          <p class="player-info-subtitle"><span class="text-dark">Preferred Foot:</span> Left</p>
          <div class="player-img"><img data-src="https://cdn.soccerwiki.org/photo.png"></div>
        "#;
        let p = parse_player_detail(147713, html);
        assert_eq!(p.born_on.as_deref(), Some("2001-02-10"));
        assert_eq!(p.height_cm, Some(182));
        assert_eq!(p.weight_kg, Some(81));
        assert_eq!(p.foot.as_deref(), Some("Left"));
        assert_eq!(p.photo_url.as_deref(), Some("https://cdn.soccerwiki.org/photo.png"));
    }

    #[test]
    fn refuses_placeholder_portraits_and_invalid_measurements() {
        let html = r#"
          <p class="player-info-subtitle"><span class="text-dark">Height (cm):</span> 1820</p>
          <div class="player-img"><img data-src="https://cdn.soccerwiki.org/missing_player.png"></div>
        "#;
        let p = parse_player_detail(1, html);
        assert_eq!(p.height_cm, None);
        assert_eq!(p.photo_url, None);
    }
}
