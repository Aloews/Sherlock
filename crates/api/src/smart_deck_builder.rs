use crate::supabase::SupabaseRest;
use chrono::{DateTime, Datelike, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use unicode_normalization::UnicodeNormalization;

const MAX_TARGET: usize = 100;
const MAX_CATALOG: usize = 1700;
const MODEL_CATALOG: usize = 100;
const PAGE_SIZE: usize = 1000;
const NON_PLAYER_CATEGORIES: &[&str] = &[
    "term", "referee", "coach", "stadium", "club_nickname",
    "commentator", "position", "woman", "derby", "trophy", "era",
];
const CARD_FIELDS: &str =
    "id,name,name_en,photo_url,category,country,position_ru,fame,tags,legend_career";

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct SmartDeckRequest {
    pub init_data: Option<String>,
    pub prompt: Option<String>,
    pub language: Option<String>,
    pub target_card_count: Option<usize>,
    pub current_card_ids: Option<Vec<String>>,
    pub job_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct CardRow {
    id: String,
    name: String,
    name_en: Option<String>,
    photo_url: Option<String>,
    category: String,
    country: Option<String>,
    position_ru: Option<String>,
    fame: Option<i64>,
    tags: Option<Vec<String>>,
    legend_career: Option<Value>,
}

#[derive(Clone, Debug, Deserialize)]
struct LocalJob {
    id: String,
    status: String,
    payload: Option<Value>,
    result: Option<Value>,
    error_code: Option<String>,
}

#[derive(Clone, Debug)]
struct QueryIntent {
    country_codes: Vec<String>,
    country_names: Vec<String>,
    position: Option<&'static str>,
    category: Option<String>,
    women: bool,
    club_query: Option<String>,
    era: Option<(i32, i32)>,
    constrained: bool,
}

#[derive(Clone, Debug, Serialize)]
struct ModelCard {
    id: String,
    name: String,
    name_en: Option<String>,
    category: String,
    country: Option<String>,
    position_ru: Option<String>,
    fame: Option<i64>,
    tags: Vec<String>,
    legend_career: Value,
}

fn query(items: &[(&str, String)]) -> Vec<(String, String)> {
    items.iter().map(|(key, value)| ((*key).to_owned(), value.clone())).collect()
}

fn clean(value: Option<&str>, max_chars: usize) -> String {
    value.unwrap_or("").replace('<', "").replace('>', "").trim().chars().take(max_chars).collect()
}

fn clamp_target(value: Option<usize>) -> usize {
    value.unwrap_or(20).clamp(3, MAX_TARGET)
}

fn uuid_like(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 { return false; }
    bytes.iter().enumerate().all(|(index, byte)| {
        if [8, 13, 18, 23].contains(&index) {
            *byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    })
}

fn normalize(value: &str) -> String {
    value.nfkd()
        .filter(|ch| !unicode_normalization::char::is_combining_mark(*ch))
        .flat_map(char::to_lowercase)
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn tokens(value: &str) -> BTreeSet<String> {
    normalize(value).split_whitespace().map(str::to_owned).collect()
}

fn club_tokens(value: &str) -> BTreeSet<String> {
    let normalized = normalize(value);
    let canonical = match normalized.as_str() {
        "реала" | "реал" | "реал мадрид" | "real" | "real madrid" => "real madrid",
        "барселоны" | "барселона" | "barca" | "barcelona" => "barcelona",
        "арсенала" | "арсенал" | "arsenal" => "arsenal",
        "ливерпуля" | "ливерпуль" | "liverpool" => "liverpool",
        "челси" | "chelsea" => "chelsea",
        "баварии" | "бавария" | "bayern" | "bayern munich" => "bayern munich",
        "милана" | "милан" | "milan" | "ac milan" => "milan",
        "интера" | "интер" | "inter" | "inter milan" => "inter milan",
        "ювентуса" | "ювентус" | "juventus" => "juventus",
        "манчестер юнайтед" | "man utd" | "manchester united" => "manchester united",
        _ => normalized.as_str(),
    };
    tokens(canonical).into_iter()
        .filter(|token| !["fc", "cf", "afc", "sc", "pfc", "club", "football", "the"].contains(&token.as_str()))
        .collect()
}

fn canonical_club_name(value: &str) -> String {
    let without_year = Regex::new(r"\b(?:19|20)\d{2}\b").expect("static regex")
        .replace(value, "")
        .to_string();
    let normalized = normalize(without_year.trim_matches(|ch: char| matches!(ch, '«' | '»' | '"' | '\'')));
    let aliases: &[(&str, &str)] = &[
        ("real", "real madrid"), ("real madrid", "real madrid"),
        ("barcelona", "barcelona"), ("barca", "barcelona"),
        ("arsenal", "arsenal"), ("liverpool", "liverpool"),
        ("manchester united", "manchester united"), ("man utd", "manchester united"),
        ("chelsea", "chelsea"), ("bayern", "bayern munich"),
        ("bayern munich", "bayern munich"), ("ac milan", "milan"),
        ("milan", "milan"), ("inter", "inter milan"),
        ("inter milan", "inter milan"), ("juventus", "juventus"),
    ];
    if let Some((_, canonical)) = aliases.iter().find(|(alias, _)| {
        normalized == *alias || normalized == format!("{alias} fc") || normalized == format!("{alias} cf")
    }) {
        return (*canonical).to_owned();
    }
    without_year.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '«' | '»' | '"' | '\''))
        .trim().to_owned()
}

fn parse_intent(prompt: &str) -> QueryIntent {
    let lower = normalize(prompt);
    let mut country_codes = Vec::new();
    let mut country_names = Vec::new();

    const COUNTRIES: &[(&[&str], &str, &str)] = &[
        (&["франци", "france", "french"], "FR", "france"),
        (&["германи", "germany", "german"], "DE", "germany"),
        (&["англи", "england", "english"], "GB", "england"),
        (&["испан", "spain", "spanish"], "ES", "spain"),
        (&["итали", "italy", "italian"], "IT", "italy"),
        (&["бразили", "brazil", "brazilian"], "BR", "brazil"),
        (&["аргентин", "argentina", "argentinian"], "AR", "argentina"),
        (&["португали", "portugal", "portuguese"], "PT", "portugal"),
        (&["нидерланд", "голланд", "netherlands", "dutch"], "NL", "netherlands"),
        (&["бельги", "belgium", "belgian"], "BE", "belgium"),
        (&["хорвати", "croatia", "croatian"], "HR", "croatia"),
        (&["росси", "russia", "russian"], "RU", "russia"),
        (&["япони", "japan", "japanese"], "JP", "japan"),
        (&["коре", "korea", "korean"], "KR", "korea"),
        (&["сша", "usa", "united states", "american"], "US", "usa"),
        (&["мексик", "mexico", "mexican"], "MX", "mexico"),
        (&["нигери", "nigeria", "nigerian"], "NG", "nigeria"),
        (&["сенегал", "senegalese"], "SN", "senegal"),
        (&["камерун", "cameroon", "cameroonian"], "CM", "cameroon"),
        (&["марокко", "morocco", "moroccan"], "MA", "morocco"),
        (&["египет", "egypt", "egyptian"], "EG", "egypt"),
        (&["уругва", "uruguay", "uruguayan"], "UY", "uruguay"),
        (&["колумби", "colombia", "colombian"], "CO", "colombia"),
        (&["чили", "chile", "chilean"], "CL", "chile"),
        (&["швеци", "sweden", "swedish"], "SE", "sweden"),
        (&["норвеги", "norway", "norwegian"], "NO", "norway"),
        (&["дани", "denmark", "danish"], "DK", "denmark"),
        (&["польш", "poland", "polish"], "PL", "poland"),
        (&["украин", "ukraine", "ukrainian"], "UA", "ukraine"),
        (&["серби", "serbia", "serbian"], "RS", "serbia"),
        (&["швейцари", "switzerland", "swiss"], "CH", "switzerland"),
        (&["австри", "austria", "austrian"], "AT", "austria"),
        (&["чехи", "czechia", "czech"], "CZ", "czechia"),
        (&["турци", "turkey", "turkish"], "TR", "turkey"),
        (&["ивуар", "cote d ivoire", "ivorian"], "CI", "cote d ivoire"),
    ];
    for (aliases, code, name) in COUNTRIES {
        if aliases.iter().any(|alias| lower.contains(&normalize(alias))) {
            country_codes.push((*code).to_owned());
            country_names.push((*name).to_owned());
        }
    }
    country_codes.sort();
    country_codes.dedup();

    let position = if lower.contains("вратар") || lower.contains("голкипер") || lower.contains("goalkeeper") || lower.contains("keeper") {
        Some("goalkeeper")
    } else if lower.contains("защит") || lower.contains("defender") || lower.contains("centre back") || lower.contains("center back") {
        Some("defender")
    } else if lower.contains("полузащит") || lower.contains("опорник") || lower.contains("midfielder") {
        Some("midfielder")
    } else if lower.contains("нападающ") || lower.contains("форвард") || lower.contains("striker") || lower.contains("forward") {
        Some("forward")
    } else {
        None
    };

    let category = if lower.contains("тренер") || lower.contains("coach") {
        Some("coach".to_owned())
    } else if lower.contains("судь") || lower.contains("referee") {
        Some("referee".to_owned())
    } else if lower.contains("стадион") || lower.contains("stadium") {
        Some("stadium".to_owned())
    } else if lower.contains("клуб") || lower.contains("club") || lower.contains("команд") {
        Some("club".to_owned())
    } else {
        None
    };
    let women = lower.contains("футболистк")
        || lower.contains("женщин футбол")
        || lower.contains("женск футбол")
        || lower.contains("women football")
        || lower.contains("female player")
        || lower.contains("women player");
    let year_pattern = Regex::new(r"\b(19\d{2}|20\d{2})\s*(?:[-–—]\s*(19\d{2}|20\d{2}))?").expect("static regex");
    let mut era = year_pattern.captures(prompt).and_then(|capture| {
        let start = capture.get(1)?.as_str().parse::<i32>().ok()?;
        let end = capture.get(2).and_then(|v| v.as_str().parse::<i32>().ok()).unwrap_or(start);
        (start <= end && start >= 1850 && end <= Utc::now().year()).then_some((start, end))
    });
    let decade_pattern = Regex::new(r"(?i)(19|20)(\d)0\s*(?:s|х|е)").expect("static regex");
    if let Some(capture) = decade_pattern.captures(prompt) {
        let prefix = capture.get(1).and_then(|v| v.as_str().parse::<i32>().ok()).unwrap_or(20);
        let digit = capture.get(2).and_then(|v| v.as_str().parse::<i32>().ok()).unwrap_or(0);
        let start = prefix * 100 + digit * 10;
        era = Some((start, start + 9));
    }
    let quoted_club_pattern = Regex::new(r#"(?i)(?:клуба|club|of)\s+[«"']([^»"']{2,60})[»"']"#).expect("static regex");
    let club_pattern = Regex::new(
        r"(?i)(?:игроки|игроков|футболисты|футболистки|footballers|players)\s+(?:клуба\s+|of\s+)?([\p{L}\p{N} .'-]{2,60})"
    ).expect("static regex");
    let club_query_raw = quoted_club_pattern.captures(prompt).and_then(|capture| capture.get(1))
        .map(|value| value.as_str().trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| club_pattern.captures(prompt).and_then(|capture| capture.get(1))
            .map(|value| value.as_str().split(|ch: char| matches!(ch, '?' | '!' | '.' | ',')).next().unwrap_or("").trim().trim_end_matches(" в").trim().to_owned())
            .filter(|value| !value.is_empty()))
        .or_else(|| {
            let aliases = [
                "Реала", "Реал Мадрид", "Real Madrid", "Барселоны", "Барселона", "Barcelona",
                "Манчестер Юнайтед", "Manchester United", "Арсенала", "Арсенал", "Arsenal",
                "Ливерпуля", "Ливерпуль", "Liverpool", "Челси", "Chelsea", "Баварии", "Bayern Munich",
                "Милана", "AC Milan", "Интера", "Inter Milan", "Ювентуса", "Juventus",
            ];
            aliases.iter().find(|alias| lower.contains(&normalize(alias))).map(|alias| {
                match *alias {
                    "Реала" => "Реал Мадрид".to_owned(),
                    "Барселоны" => "Барселона".to_owned(),
                    "Арсенала" => "Арсенал".to_owned(),
                    "Ливерпуля" => "Ливерпуль".to_owned(),
                    "Баварии" => "Бавария".to_owned(),
                    "Милана" => "Милан".to_owned(),
                    "Интера" => "Интер".to_owned(),
                    "Ювентуса" => "Ювентус".to_owned(),
                    other => other.to_owned(),
                }
            })
        })
        .or_else(|| {
            let at = lower.find(" for ").or_else(|| lower.find("из "))?;
            let tail = prompt.get(at + 4..)?.split(|ch: char| matches!(ch, '?' | '!' | '.' | ',')).next()?.trim();
            (tail.len() >= 3 && tail.len() <= 60).then_some(tail.to_owned())
        });

    let club_query = club_query_raw.map(|value| canonical_club_name(&value));
    let constrained = !country_codes.is_empty()
        || position.is_some()
        || category.is_some()
        || women
        || club_query.is_some()
        || era.is_some();

    QueryIntent { country_codes, country_names, position, category, women, club_query, era, constrained }
}

fn category_allowed(card: &CardRow, intent: &QueryIntent) -> bool {
    if let Some(category) = &intent.category {
        return card.category == *category;
    }
    if intent.women {
        return card.category == "woman" || card.category == "player";
    }
    if intent.position.is_some() {
        return card.category == "player" || card.category == "woman";
    }
    true
}

fn country_allowed(card: &CardRow, intent: &QueryIntent) -> bool {
    if intent.country_codes.is_empty() {
        return true;
    }
    card.country.as_deref().is_some_and(|country| {
        intent.country_codes.iter().any(|code| country.eq_ignore_ascii_case(code))
            || intent.country_names.iter().any(|name| normalize(country).contains(name))
    })
}

fn position_allowed(card: &CardRow, intent: &QueryIntent) -> bool {
    let Some(position) = intent.position else { return true };
    let text = normalize(&format!(
        "{} {}",
        card.position_ru.as_deref().unwrap_or(""),
        card.tags.as_deref().unwrap_or_default().join(" ")
    ));
    match position {
        "goalkeeper" => text.contains("вратар") || text.contains("goalkeeper") || text.contains("keeper") || text == "gk",
        "defender" => text.contains("защит") || text.contains("defend") || text.contains("centre back") || text.contains("center back") || text == "df" || text == "def",
        "midfielder" => text.contains("полузащит") || text.contains("midfield") || text == "mf" || text == "mid",
        "forward" => text.contains("нападающ") || text.contains("форвард") || text.contains("striker") || text.contains("forward") || text == "fw" || text == "att",
        _ => false,
    }
}

fn matches_any_stint_in_era(card: &CardRow, era: (i32, i32)) -> bool {
    let Some(clubs) = card.legend_career.as_ref()
        .and_then(|value| value.get("clubs"))
        .and_then(Value::as_array)
    else { return false };
    let year_pattern = Regex::new(r"(\\d{4})(?:\\D+(\\d{4}))?").expect("static regex");
    clubs.iter().any(|stint| {
        let years = stint.get("years").and_then(Value::as_str).unwrap_or("");
        let Some(capture) = year_pattern.captures(years) else { return false };
        let start = capture.get(1).and_then(|value| value.as_str().parse::<i32>().ok()).unwrap_or(0);
        let end = capture.get(2).and_then(|value| value.as_str().parse::<i32>().ok())
            .unwrap_or(Utc::now().year());
        start <= era.1 && end >= era.0 && start <= end
    })
}

fn matches_explicit_intent(card: &CardRow, prompt: &str, intent: &QueryIntent) -> bool {
    let history_match = if let Some(club) = intent.club_query.as_deref() {
        matches_historical_stint(card, club, intent.era)
    } else if let Some(era) = intent.era {
        matches_any_stint_in_era(card, era)
    } else {
        true
    };
    category_allowed(card, intent)
        && country_allowed(card, intent)
        && position_allowed(card, intent)
        && history_match
        && (!intent.women || card.category == "woman" || card.tags.as_deref().unwrap_or_default().iter().any(|tag| tag == "women" || tag == "female"))
        && !prompt.trim().is_empty()
}

fn matches_historical_stint(card: &CardRow, club: &str, era: Option<(i32, i32)>) -> bool {
    let Some(clubs) = card.legend_career.as_ref().and_then(|value| value.get("clubs")).and_then(Value::as_array) else {
        return false;
    };
    clubs.iter().any(|stint| {
        let labels = [
            stint.get("club").and_then(Value::as_str),
            stint.get("club_en").and_then(Value::as_str),
        ];
        let club_match = labels.into_iter().flatten().any(|label| {
            let a = club_tokens(club);
            let b = club_tokens(label);
            !a.is_empty() && a == b
        });
        if !club_match { return false; }
        let Some((from, to)) = era else { return true };
        let years = stint.get("years").and_then(Value::as_str).unwrap_or("");
        let year = Regex::new(r"(\d{4})(?:\D+(\d{4}))?").expect("static regex");
        let Some(capture) = year.captures(years) else { return false };
        let start = capture.get(1).and_then(|v| v.as_str().parse::<i32>().ok()).unwrap_or(0);
        let end = capture.get(2).and_then(|v| v.as_str().parse::<i32>().ok()).unwrap_or(Utc::now().year());
        start <= to && end >= from && start <= end
    })
}

fn card_output(card: &CardRow) -> Value {
    json!({
        "id": card.id,
        "name": card.name,
        "name_en": card.name_en,
        "photo_url": card.photo_url,
        "category": card.category,
    })
}

async fn get_catalog(
    db: &SupabaseRest,
    prompt: &str,
    intent: &QueryIntent,
    current_ids: &[String],
    target: usize,
) -> Result<Vec<CardRow>, String> {
    let mut rows = Vec::new();
    let categories = if intent.category.is_some() {
        vec![intent.category.as_deref().unwrap_or("player").to_owned()]
    } else if intent.women {
        vec!["player".to_owned(), "woman".to_owned()]
    } else {
        vec!["player".to_owned(), "club".to_owned()]
    };

    for category in &categories {
        let page: Vec<CardRow> = db.select(
            "cards",
            &query(&[
                ("select", CARD_FIELDS.into()),
                ("active", "is.true".into()),
                ("category", format!("eq.{category}")),
                ("order", "fame.desc.nullslast,id.asc".into()),
                ("limit", if category == "player" || category == "woman" { "600" } else { "250" }.into()),
            ]),
        ).await?;
        rows.extend(page);
    }

    if !intent.category.is_some() && !intent.women && !intent.country_codes.is_empty() {
        let codes = intent.country_codes.join(",");
        let page: Vec<CardRow> = db.select(
            "cards",
            &query(&[
                ("select", CARD_FIELDS.into()),
                ("active", "is.true".into()),
                ("country", format!("in.({codes})")),
                ("category", "in.(player,woman)".into()),
                ("order", "fame.desc.nullslast,id.asc".into()),
                ("limit", "1000".into()),
            ]),
        ).await?;
        rows.extend(page);
    }

    if !current_ids.is_empty() {
        let ids = current_ids.join(",");
        let current: Vec<CardRow> = db.select(
            "cards",
            &query(&[
                ("select", CARD_FIELDS.into()),
                ("active", "is.true".into()),
                ("id", format!("in.({ids})")),
                ("limit", target.to_string()),
            ]),
        ).await?;
        rows.extend(current);
    }

    let terms: Vec<String> = prompt.split(|ch: char| !ch.is_alphanumeric())
        .filter(|term| term.chars().count() >= 3)
        .map(str::to_owned).take(8).collect();
    if !terms.is_empty() {
        let clauses = terms.iter().map(|term| {
            let safe = term.chars().filter(|ch| ch.is_alphanumeric()).collect::<String>();
            format!("name.ilike.%{safe}%,name_en.ilike.%{safe}%")
        }).collect::<Vec<_>>().join(",");
        let named: Vec<CardRow> = db.select(
            "cards",
            &query(&[
                ("select", CARD_FIELDS.into()),
                ("active", "is.true".into()),
                ("or", format!("({clauses})")),
                ("limit", "160".into()),
            ]),
        ).await?;
        rows.extend(named);
    }

    let current_set: BTreeSet<&str> = current_ids.iter().map(String::as_str).collect();
    let mut by_id = BTreeMap::<String, CardRow>::new();
    for row in rows {
        if current_set.contains(row.id.as_str())
            || matches_explicit_intent(&row, prompt, intent)
        {
            // Every catalogue query above is filtered by active=true.
            by_id.entry(row.id.clone()).or_insert(row);
        }
    }
    let mut result: Vec<CardRow> = by_id.into_values().collect();
    result.sort_by(|left, right| {
        right.fame.unwrap_or(-1).cmp(&left.fame.unwrap_or(-1))
            .then_with(|| left.name.cmp(&right.name))
    });
    result.truncate(MAX_CATALOG);
    Ok(result)
}

async fn historical_deck(
    db: &SupabaseRest,
    club: &str,
    era: Option<(i32, i32)>,
    current_ids: &[String],
    target: usize,
) -> Result<Vec<CardRow>, String> {
    let mut catalog = Vec::new();
    let mut offset = 0usize;
    loop {
        let page: Vec<CardRow> = db.select(
            "cards",
            &query(&[
                ("select", CARD_FIELDS.into()),
                ("active", "is.true".into()),
                ("category", "eq.player".into()),
                ("legend_career", "not.is.null".into()),
                ("order", "fame.desc.nullslast,id.asc".into()),
                ("limit", PAGE_SIZE.to_string()),
                ("offset", offset.to_string()),
            ]),
        ).await?;
        let count = page.len();
        catalog.extend(page);
        if count < PAGE_SIZE || offset >= 10_000 { break; }
        offset += PAGE_SIZE;
    }

    let current_set: BTreeSet<&str> = current_ids.iter().map(String::as_str).collect();
    let mut selected = Vec::new();
    for card in &catalog {
        if card.category == "player" && current_set.contains(card.id.as_str()) {
            selected.push(card.clone());
        }
    }
    let mut candidates: Vec<CardRow> = catalog.into_iter()
        .filter(|card| !current_set.contains(card.id.as_str()))
        .filter(|card| matches_historical_stint(card, club, era))
        .collect();
    candidates.sort_by(|left, right| {
        right.fame.unwrap_or(-1).cmp(&left.fame.unwrap_or(-1))
            .then_with(|| left.name.cmp(&right.name))
    });
    for card in candidates {
        if selected.len() >= target { break; }
        selected.push(card);
    }
    selected.truncate(target);
    if selected.len() < 3 { return Ok(Vec::new()); }
    Ok(selected)
}

fn recoverable_worker_error(error: Option<&str>) -> bool {
    error.is_some_and(|value| {
        value == "TimeoutError:timed out"
            || value.starts_with("JSONDecodeError:Unterminated string starting at:")
    })
}

async fn canonical_cards(
    db: &SupabaseRest,
    ids: &[String],
    prompt: &str,
    intent: &QueryIntent,
    current_ids: &[String],
) -> Result<Vec<CardRow>, String> {
    if ids.is_empty() { return Ok(Vec::new()); }
    let cards: Vec<CardRow> = db.select(
        "cards",
        &query(&[
            ("select", CARD_FIELDS.into()),
            ("active", "is.true".into()),
            ("id", format!("in.({})", ids.join(","))),
            ("limit", ids.len().to_string()),
        ]),
    ).await?;
    let by_id: BTreeMap<String, CardRow> = cards.into_iter().map(|card| (card.id.clone(), card)).collect();
    let current_set: BTreeSet<&str> = current_ids.iter().map(String::as_str).collect();
    let verified = ids.iter()
        .filter_map(|id| by_id.get(id))
        .filter(|card| current_set.contains(card.id.as_str())
            || matches_explicit_intent(card, prompt, intent))
        .cloned()
        .collect();
    Ok(verified)
}

/// Telegram-authenticated smart deck builder. Only a source-backed catalog is
/// sent to local inference. Polling, recovery and returned IDs remain scoped to
/// the authenticated owner and revalidated against active canonical cards.
pub(crate) async fn build_smart_deck(
    db: &SupabaseRest,
    request: SmartDeckRequest,
) -> Result<(u16, Value), String> {
    let init_data = clean(request.init_data.as_deref(), 4096);
    if init_data.is_empty() {
        return Ok((401, json!({ "error": "telegram_auth_required" })));
    }
    let player_id: i64 = match db.rpc(
        "tg_validate_init_data",
        &json!({ "p_init_data": init_data }),
    ).await {
        Ok(value) if value > 0 => value,
        _ => return Ok((401, json!({ "error": "telegram_auth_invalid" }))),
    };
    let players: Vec<Value> = db.select(
        "players",
        &query(&[
            ("select", "id".into()),
            ("id", format!("eq.{player_id}")),
            ("limit", "1".into()),
        ]),
    ).await?;
    if players.is_empty() {
        return Ok((403, json!({ "error": "player_not_found" })));
    }

    let language = if request.language.as_deref() == Some("en") { "en" } else { "ru" };
    let current_ids: Vec<String> = request.current_card_ids.unwrap_or_default().into_iter()
        .filter(|id| uuid_like(id)).take(MAX_TARGET).collect();
    let job_id = clean(request.job_id.as_deref(), 80);
    if !job_id.is_empty() {
        let jobs: Vec<LocalJob> = db.select(
            "local_ai_jobs",
            &query(&[
                ("select", "id,status,payload,result,error_code".into()),
                ("id", format!("eq.{job_id}")),
                ("kind", "eq.smart_deck_build".into()),
                ("owner_telegram_id", format!("eq.{player_id}")),
                ("limit", "1".into()),
            ]),
        ).await?;
        let Some(job) = jobs.first() else {
            return Ok((404, json!({ "error": "job_not_found" })));
        };
        let payload = job.payload.as_ref().unwrap_or(&Value::Null);
        let prompt = clean(payload.get("prompt").and_then(Value::as_str), 1000);
        let target = clamp_target(payload.get("target_card_count").and_then(Value::as_u64).map(|value| value as usize));
        let current = payload.get("current_card_ids").and_then(Value::as_array)
            .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).filter(|id| uuid_like(id)).take(target).collect::<Vec<_>>())
            .unwrap_or_default();
        let intent = parse_intent(&prompt);

        if job.status == "queued" || job.status == "running" {
            if let Some(club) = intent.club_query.as_deref() {
                let historical = historical_deck(db, club, intent.era, &current, target).await?;
                if !historical.is_empty() {
                    let period = intent.era.map(|(start,end)| format!(" {start}–{end}")).unwrap_or_default();
                    return Ok((200, json!({
                        "status": "completed",
                        "job_id": job.id,
                        "title": prompt,
                        "message": if language == "ru" {
                            format!("Готово: {} карточек подобраны по подтверждённой истории выступлений за клуб{period}.", historical.len())
                        } else {
                            format!("Done: {} cards matched verified club-career records{period}.", historical.len())
                        },
                        "cards": historical.iter().map(card_output).collect::<Vec<_>>(),
                    })));
                }
            }
            return Ok((200, json!({ "status": job.status, "job_id": job.id })));
        }

        if job.status == "completed" {
            let saved_catalog = payload.get("catalog").and_then(Value::as_array)
                .cloned().unwrap_or_default();
            let allowed: BTreeSet<String> = saved_catalog.iter()
                .filter_map(|row| row.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect();
            let proposed: Vec<String> = job.result.as_ref()
                .and_then(|result| result.get("card_ids"))
                .and_then(Value::as_array)
                .into_iter().flatten().filter_map(Value::as_str)
                .filter(|id| allowed.contains(*id))
                .map(str::to_owned).collect();
            let unique: Vec<String> = proposed.into_iter()
                .chain(current.iter().cloned())
                .collect::<BTreeSet<_>>().into_iter().take(target).collect();
            let verified = canonical_cards(db, &unique, &prompt, &intent, &current).await?;
            if verified.len() < 3 {
                return Ok((422, json!({ "status": "failed", "error": "not_enough_cards" })));
            }
            let result = job.result.as_ref().unwrap_or(&Value::Null);
            return Ok((200, json!({
                "status": "completed",
                "job_id": job.id,
                "title": clean(result.get("title").and_then(Value::as_str), 70),
                "message": clean(result.get("message").and_then(Value::as_str), 300),
                "cards": verified.iter().map(card_output).collect::<Vec<_>>(),
            })));
        }

        if job.status == "failed" && recoverable_worker_error(job.error_code.as_deref()) {
            if let Some(club) = intent.club_query.as_deref() {
                let historical = historical_deck(db, club, intent.era, &current, target).await?;
                if !historical.is_empty() {
                    return Ok((200, json!({
                        "status": "completed",
                        "job_id": job.id,
                        "selection_mode": "verified_history_fallback",
                        "title": prompt,
                        "cards": historical.iter().map(card_output).collect::<Vec<_>>(),
                    })));
                }
            }
            let saved_catalog = payload.get("catalog").and_then(Value::as_array)
                .cloned().unwrap_or_default();
            let candidate_ids: Vec<String> = saved_catalog.iter()
                .filter_map(|row| row.get("id").and_then(Value::as_str).map(str::to_owned))
                .filter(|id| uuid_like(id)).collect::<BTreeSet<_>>().into_iter().take(100).collect();
            let fallback_ids: Vec<String> = candidate_ids.into_iter()
                .chain(current.iter().cloned()).collect::<BTreeSet<_>>().into_iter().take(target).collect();
            let fallback = canonical_cards(db, &fallback_ids, &prompt, &intent, &current).await?;
            if fallback.len() >= 3 {
                return Ok((200, json!({
                    "status": "completed",
                    "job_id": job.id,
                    "selection_mode": "verified_catalog_fallback",
                    "title": if prompt.is_empty() { "Моя футбольная колода" } else { &prompt },
                    "cards": fallback.iter().take(target).map(card_output).collect::<Vec<_>>(),
                })));
            }
        }
        return Ok((502, json!({ "status": "failed", "error": job.error_code.as_deref().unwrap_or("deck_build_failed") })));
    }

    let prompt = clean(request.prompt.as_deref(), 1000);
    if prompt.chars().count() < 3 {
        return Ok((400, json!({ "error": "prompt_required" })));
    }
    let target = clamp_target(request.target_card_count);
    let intent = parse_intent(&prompt);

    if let Some(club) = intent.club_query.as_deref() {
        let historical = historical_deck(db, club, intent.era, &current_ids, target).await?;
        if !historical.is_empty() {
            let period = intent.era.map(|(start,end)| format!(" в {start}–{end} годах")).unwrap_or_default();
            return Ok((200, json!({
                "title": prompt,
                "message": if language == "ru" {
                    format!("Готово: {} карточек подобраны по подтверждённой истории выступлений за клуб{period}.", historical.len())
                } else {
                    format!("Done: {} cards matched verified club-career records.", historical.len())
                },
                "cards": historical.iter().map(card_output).collect::<Vec<_>>(),
            })));
        }
        if intent.era.is_some() {
            return Ok((422, json!({
                "error": "not_enough_cards",
                "message": if language == "ru" { "Не удалось подтвердить достаточно игроков клуба за указанный период." } else { "Not enough verified club players for the requested period." }
            })));
        }
    }

    let allowed: bool = db.rpc(
        "consume_smart_deck_builder_quota",
        &json!({ "p_player_id": player_id }),
    ).await?;
    if !allowed {
        return Ok((429, json!({ "error": "rate_limited" })));
    }

    let catalog = get_catalog(db, &prompt, &intent, &current_ids, target).await?;
    if catalog.len() < 3 {
        return Ok((422, json!({
            "error": "not_enough_cards",
            "message": if language == "ru" {
                "Не удалось подтвердить достаточно карточек по этим условиям. Уточни запрос."
            } else {
                "Not enough verified cards matched these criteria. Refine the request."
            }
        })));
    }

    let current_set: BTreeSet<String> = current_ids.iter().cloned().collect();
    let mut model_cards = Vec::new();
    for id in &current_ids {
        if let Some(card) = catalog.iter().find(|card| &card.id == id) {
            model_cards.push(card.clone());
        }
    }
    let mut ranked = catalog.iter().filter(|card| !current_set.contains(&card.id))
        .filter(|card| matches_explicit_intent(card, &prompt, &intent))
        .cloned().collect::<Vec<_>>();
    ranked.sort_by(|left,right| {
        right.fame.unwrap_or(-1).cmp(&left.fame.unwrap_or(-1))
            .then_with(|| left.name.cmp(&right.name))
    });
    for card in ranked {
        if model_cards.len() >= MODEL_CATALOG { break; }
        model_cards.push(card);
    }
    if model_cards.len() < 3 {
        return Ok((422, json!({ "error": "not_enough_cards" })));
    }

    let compact: Vec<ModelCard> = model_cards.iter().map(|card| ModelCard {
        id: card.id.clone(),
        name: card.name.clone(),
        name_en: card.name_en.clone(),
        category: card.category.clone(),
        country: card.country.clone(),
        position_ru: card.position_ru.clone(),
        fame: card.fame,
        tags: card.tags.clone().unwrap_or_default().into_iter().take(8).collect(),
        legend_career: json!({
            "clubs": card.legend_career.as_ref()
                .and_then(|value| value.get("clubs"))
                .and_then(Value::as_array)
                .map(|clubs| clubs.iter().take(3).cloned().collect::<Vec<_>>())
                .unwrap_or_default()
        }),
    }).collect();
    let payload: String = db.rpc(
        "enqueue_local_ai_job",
        &json!({
            "p_kind": "smart_deck_build",
            "p_owner_telegram_id": player_id,
            "p_dedupe_key": Value::Null,
            "p_payload": {
                "prompt": prompt,
                "language": language,
                "target_card_count": target,
                "current_card_ids": current_ids,
                "catalog": compact,
            },
        }),
    ).await?;

    Ok((202, json!({
        "status": "queued",
        "job_id": payload,
        "message": if language == "ru" {
            "Запрос передан локальной модели. Колода появится после обработки."
        } else {
            "Request sent to the local model. The deck will appear when processing finishes."
        }
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intent_recognizes_france_positions_womens_and_year_ranges() {
        let intent = parse_intent("лучшие нападающие Франции 2009–2012");
        assert_eq!(intent.country_codes, vec!["FR"]);
        assert_eq!(intent.position, Some("forward"));
        assert_eq!(intent.era, Some((2009, 2012)));
        assert!(intent.constrained);
        let women = parse_intent("best women football players from Brazil");
        assert!(women.women);
        assert!(women.country_codes.contains(&"BR".to_owned()));
        let legends = parse_intent("Легенды Реала");
        assert_eq!(legends.club_query.as_deref(), Some("Реал Мадрид"));
    }

    #[test]
    fn club_history_needs_a_matching_stint_and_time_overlap() {
        let card = CardRow {
            id: "c".into(),
            name: "Player".into(),
            name_en: None,
            photo_url: None,
            category: "player".into(),
            country: Some("FR".into()),
            position_ru: Some("Нападающий".into()),
            fame: Some(50),
            tags: None,
            legend_career: Some(json!({
                "clubs": [
                    { "club": "Arsenal", "club_en": "Arsenal", "years": "2008-2012" },
                    { "club": "Barcelona", "club_en": "FC Barcelona", "years": "2013-2015" }
                ]
            })),
        };
        assert!(matches_historical_stint(&card, "Arsenal FC", Some((2009, 2010))));
        assert!(!matches_historical_stint(&card, "Arsenal FC", Some((2014, 2015))));
        assert!(!matches_historical_stint(&card, "Chelsea", None));
        assert!(matches_historical_stint(&card, "Arsenal FC", None));
    }

    #[test]
    fn canonical_uuid_validation_rejects_non_card_identifiers() {
        assert!(uuid_like("550e8400-e29b-41d4-a716-446655440000"));
        assert!(!uuid_like("some-text"));
    }

    #[test]
    fn position_and_country_guards_do_not_silently_admit_wrong_cards() {
        let intent = parse_intent("French forwards");
        let card = CardRow {
            id: "c".into(),
            name: "Example".into(),
            name_en: Some("Example".into()),
            photo_url: None,
            category: "player".into(),
            country: Some("FR".into()),
            position_ru: Some("Нападающий".into()),
            fame: Some(1),
            tags: None,
            legend_career: None,
        };
        assert!(matches_explicit_intent(&card, "French forwards", &intent));
        let wrong = CardRow { country: Some("DE".into()), ..card.clone() };
        assert!(!matches_explicit_intent(&wrong, "French forwards", &intent));
        let wrong = CardRow { position_ru: Some("Защитник".into()), ..card };
        assert!(!matches_explicit_intent(&wrong, "French forwards", &intent));
    }
}
