use reqwest::Client;
use serde::Serialize;
use serde_json::Value;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::RwLock;

const API: &str = "https://www.wikidata.org/w/api.php";
const FOOTBALLER: &str = "Q937857";

#[derive(Clone, Debug, Serialize, PartialEq, Eq, Default)]
pub struct WikidataEntity {
    pub qid: String,
    pub label_en: Option<String>,
    pub label_ru: Option<String>,
    pub name_en: Option<String>,
    pub name_ru: Option<String>,
    pub is_footballer: bool,
    pub transfermarkt_id: Option<String>,
    pub image_filename: Option<String>,
    pub logo_filename: Option<String>,
    pub citizenship_qids: Vec<String>,
    pub wikipedia_sitelinks: BTreeMap<String, String>,
}

#[derive(Clone)]
pub struct WikidataClient {
    client: Client,
    cache: Arc<RwLock<BTreeMap<String, WikidataEntity>>>,
}

fn claim_values(claims: &Value, property: &str) -> Vec<String> {
    claims.get(property).and_then(Value::as_array).into_iter().flatten()
        .filter(|claim| claim.get("rank").and_then(Value::as_str) != Some("deprecated"))
        .filter_map(|claim| claim.pointer("/mainsnak/datavalue/value"))
        .filter_map(|value| {
            value.as_str().map(str::to_owned)
                .or_else(|| value.get("id").and_then(Value::as_str).map(str::to_owned))
        })
        .collect()
}

fn label(entity: &Value, lang: &str) -> Option<String> {
    entity.pointer(&format!("/labels/{lang}/value")).and_then(Value::as_str)
        .map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned)
}

pub fn commons_image_url(filename: &str, width: u32) -> Option<String> {
    let filename = filename.trim();
    if filename.is_empty() || width == 0 { return None; }
    let normalized_filename = filename.replace(' ', "_");
    let encoded = urlencoding::encode(&normalized_filename);
    Some(format!("https://commons.wikimedia.org/wiki/Special:FilePath/{encoded}?width={width}"))
}

impl WikidataClient {
    pub fn new(contact: Option<&str>) -> Result<Self, String> {
        let contact = contact.filter(|v| !v.trim().is_empty()).unwrap_or("https://github.com/Aloews/Sherlock");
        let client = Client::builder()
            .user_agent(format!("SherlockScholesBot/1.0 ({contact})"))
            .timeout(Duration::from_secs(30))
            .build().map_err(|e| e.to_string())?;
        Ok(Self { client, cache: Arc::new(RwLock::new(BTreeMap::new())) })
    }

    async fn api(&self, params: &[(&str, String)]) -> Result<Value, String> {
        for attempt in 0..3 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            match self.client.get(API).query(params).send().await {
                Ok(response) if response.status().is_success() => {
                    return response.json::<Value>().await.map_err(|e| format!("Wikidata returned invalid JSON: {e}"));
                }
                Ok(response) if response.status().as_u16() == 429 || response.status().is_server_error() => {
                    if attempt == 2 { return Err(format!("Wikidata returned HTTP {}", response.status())); }
                }
                Ok(response) => return Err(format!("Wikidata returned HTTP {}", response.status())),
                Err(error) if attempt == 2 => return Err(format!("Wikidata request failed: {error}")),
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_secs(2_u64.pow((attempt + 1) as u32).min(30))).await;
        }
        Err("Wikidata retry budget exhausted".into())
    }

    pub async fn entity(&self, qid: &str) -> Result<Option<WikidataEntity>, String> {
        if !valid_qid(qid) { return Err("invalid Wikidata QID".into()); }
        if let Some(cached) = self.cache.read().await.get(qid).cloned() {
            return Ok(Some(cached));
        }
        let payload = self.api(&[
            ("action", "wbgetentities".into()), ("ids", qid.into()),
            ("props", "claims|labels|sitelinks".into()), ("languages", "ru|en".into()),
            ("format", "json".into()),
        ]).await?;
        let Some(entity) = payload.pointer(&format!("/entities/{qid}")) else { return Ok(None) };
        if entity.get("missing").is_some() { return Ok(None); }
        let claims = entity.get("claims").cloned().unwrap_or(Value::Null);
        let occupations = claim_values(&claims, "P106");
        let citizenship_qids = claim_values(&claims, "P27");
        let sitelinks = entity.get("sitelinks").and_then(Value::as_object);
        let mut wikipedia_sitelinks = BTreeMap::new();
        if let Some(sitelinks) = sitelinks {
            for (site, value) in sitelinks {
                if !site.ends_with("wiki") || matches!(site.as_str(), "commonswiki" | "specieswiki" | "metawiki" | "sourceswiki" | "mediawikiwiki" | "wikidatawiki" | "outreachwiki" | "incubatorwiki" | "abstractwiki" | "foundationwiki" | "testwiki") {
                    continue;
                }
                if let Some(title) = value.get("title").and_then(Value::as_str) {
                    wikipedia_sitelinks.insert(site.clone(), title.to_owned());
                }
            }
        }
        let result = WikidataEntity {
            qid: qid.to_owned(),
            label_en: label(entity, "en"),
            label_ru: label(entity, "ru"),
            name_en: wikipedia_sitelinks.get("enwiki").cloned(),
            name_ru: wikipedia_sitelinks.get("ruwiki").cloned(),
            is_footballer: occupations.iter().any(|v| v == FOOTBALLER),
            transfermarkt_id: claim_values(&claims, "P2446").into_iter().find(|v| v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty()),
            image_filename: claim_values(&claims, "P18").into_iter().next(),
            logo_filename: claim_values(&claims, "P154").into_iter().next(),
            citizenship_qids,
            wikipedia_sitelinks,
        };
        self.cache.write().await.insert(qid.to_owned(), result.clone());
        Ok(Some(result))
    }

    /// Search only returns a candidate; every result is verified via occupation P106.
    pub async fn search_footballer(&self, name: &str, limit: u8) -> Result<Option<WikidataEntity>, String> {
        let name = name.trim();
        if name.is_empty() { return Err("player name is required".into()); }
        let limit = limit.clamp(1, 10);
        let payload = self.api(&[
            ("action", "wbsearchentities".into()), ("search", name.into()),
            ("language", "en".into()), ("type", "item".into()),
            ("limit", limit.to_string()), ("format", "json".into()),
        ]).await?;
        let candidates = payload.get("search").and_then(Value::as_array).cloned().unwrap_or_default();
        for candidate in candidates {
            let Some(qid) = candidate.get("id").and_then(Value::as_str) else { continue };
            if !valid_qid(qid) { continue; }
            if let Some(entity) = self.entity(qid).await? {
                if entity.is_footballer { return Ok(Some(entity)); }
            }
        }
        Ok(None)
    }
}

fn valid_qid(value: &str) -> bool {
    value.strip_prefix('Q').map(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) && digits != "0").unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_non_deprecated_item_claims_are_used() {
        let claims = serde_json::json!({
            "P106": [
                {"rank":"deprecated","mainsnak":{"datavalue":{"value":{"id":"Q937857"}}}},
                {"rank":"normal","mainsnak":{"datavalue":{"value":{"id":"Q937857"}}}}
            ],
            "P2446":[{"rank":"normal","mainsnak":{"datavalue":{"value":"574671"}}}]
        });
        assert_eq!(claim_values(&claims, "P106"), vec!["Q937857"]);
        assert_eq!(claim_values(&claims, "P2446"), vec!["574671"]);
    }

    #[test]
    fn builds_commons_file_url_with_encoded_spaces() {
        assert_eq!(commons_image_url("Lionel Messi.jpg", 512).unwrap(), "https://commons.wikimedia.org/wiki/Special:FilePath/Lionel_Messi.jpg?width=512");
    }

    #[test]
    fn qids_are_validated_before_network_use() {
        assert!(valid_qid("Q937857"));
        assert!(!valid_qid("Q0"));
        assert!(!valid_qid("QABC"));
    }
}
