use leptos::prelude::*;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
struct CampaignSummary {
    id: String,
    name: String,
    status: String,
    current_year: i32,
    game_date: String,
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Debug, Deserialize)]
struct CampaignCreated {
    id: String,
    name: String,
}

#[derive(Clone, Debug, Deserialize)]
struct CampaignDetail {
    campaign: CampaignSummary,
}

#[derive(Clone, Debug, Deserialize)]
struct CampaignSquadPlayer {
    id: String,
    full_name: String,
    position: String,
    shirt_number: i16,
    age: i16,
    pace: i16,
    shooting: i16,
    passing: i16,
    defending: i16,
    physical: i16,
    goalkeeping: i16,
    stamina: i16,
    morale: i16,
    fatigue: i16,
    potential: i16,
    market_value_minor: i64,
    wage_minor: i64,
    contract_until: Option<String>,
    injured_until: Option<String>,
    suspended_until: Option<String>,
    training_focus: Option<String>,
    training_intensity: Option<i16>,
}

#[derive(Clone, Debug, Deserialize)]
struct CampaignSquadView {
    team_name: String,
    formation: String,
    next_fixture_id: Option<String>,
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    starter_ids: Vec<String>,
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    substitute_ids: Vec<String>,
    players: Vec<CampaignSquadPlayer>,
}

#[derive(Clone, Debug, Deserialize)]
struct WorldEventSummary {
    id: String,
    event_type: String,
    game_day: i32,
    location_key: String,
    state: String,
}

#[derive(Clone, Debug, Deserialize)]
struct EligibleHeir {
    id: String,
    full_name: String,
    age: i32,
}

#[derive(Clone, Debug, Deserialize)]
struct SeasonFixtureView {
    id: String,
    matchday: i16,
    match_date: String,
    home_team: String,
    away_team: String,
    status: String,
    home_goals: Option<i16>,
    away_goals: Option<i16>,
}

#[derive(Clone, Debug, Deserialize)]
struct LeagueStandingView {
    team: String,
    played: i32,
    wins: i32,
    draws: i32,
    losses: i32,
    goals_for: i32,
    goals_against: i32,
    points: i32,
}

#[derive(Clone, Debug, Deserialize)]
struct SeasonView {
    season_year: i32,
    fixtures: Vec<SeasonFixtureView>,
    standings: Vec<LeagueStandingView>,
}

#[derive(Clone, Debug, Deserialize)]
struct MatchEventView {
    minute: i16,
    event_type: String,
    team_name: Option<String>,
    player_name: Option<String>,
    related_player_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct MatchSpatialEventView {
    minute: i16,
    event_type: String,
    from_x: i16,
    from_y: i16,
    to_x: i16,
    to_y: i16,
}

#[derive(Clone, Debug, Deserialize)]
struct PlayerHeatmapView {
    samples: i32,
}

#[derive(Clone, Debug, Deserialize)]
struct FixtureMatchView {
    fixture: SeasonFixtureView,
    events: Vec<MatchEventView>,
    spatial_events: Vec<MatchSpatialEventView>,
    heatmaps: Vec<PlayerHeatmapView>,
}


#[derive(Clone, Debug, Deserialize)]
pub(super) struct NewsFeedItem {
    pub title: String,
    pub url: String,
    pub source: String,
    pub lang: String,
    pub published_at: Option<String>,
    pub summary: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct NewsSourceStatus {
    pub name: String,
    pub lang: String,
    pub available: bool,
    pub item_count: usize,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct NewsFeedResponse {
    pub items: Vec<NewsFeedItem>,
    pub sources: Vec<NewsSourceStatus>,
    pub refreshed_at: String,
    pub stale: bool,
}

const DEFAULT_API_URL: &str = "https://football-dynasty-api-production.up.railway.app";

#[cfg(target_arch = "wasm32")]
const API_BASE_KEY: &str = "sherlock.football-dynasty.api-base.v1";

fn normalize_api_base(raw: &str) -> Option<String> {
    let value = raw.trim().trim_end_matches('/');
    if value.is_empty()
        || value.contains('?')
        || value.contains('#')
        || value.contains(' ')
        || value.contains('\\')
        || value.contains('\n')
        || value.contains('\r')
    {
        return None;
    }
    let (scheme, rest) = value.split_once("://")?;
    if scheme != "https" && scheme != "http" {
        return None;
    }
    let authority = rest.split('/').next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    if scheme == "http"
        && !(authority == "localhost"
            || authority.starts_with("localhost:")
            || authority == "127.0.0.1"
            || authority.starts_with("127.0.0.1:")
            || authority == "[::1]"
            || authority.starts_with("[::1]:"))
    {
        return None;
    }
    Some(value.to_string())
}

fn compiled_api_base() -> Option<String> {
    option_env!("SHERLOCK_DYNASTY_API_URL").and_then(normalize_api_base)
}

fn api_base() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    if let Some(saved) = web_sys::window()
        .and_then(|window| window.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(API_BASE_KEY).ok().flatten())
        .and_then(|value| normalize_api_base(&value))
    {
        return Some(saved);
    }
    compiled_api_base()
}


#[cfg(target_arch = "wasm32")]
pub(super) async fn fetch_public_news() -> Result<NewsFeedResponse, String> {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Request, RequestInit, Response};

    let base = api_base()
        .or_else(|| normalize_api_base(DEFAULT_API_URL))
        .ok_or_else(|| "Адрес новостного API не настроен".to_string())?;
    let options = RequestInit::new();
    options.set_method("GET");
    let request = Request::new_with_str_and_init(
        &format!("{base}/api/v1/news"),
        &options,
    )
    .map_err(js_error)?;
    request
        .headers()
        .set("accept", "application/json")
        .map_err(js_error)?;

    let window = web_sys::window().ok_or_else(|| "Окно браузера недоступно".to_string())?;
    let response_value = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(js_error)?;
    let response: Response = response_value.dyn_into().map_err(js_error)?;
    let body = JsFuture::from(response.text().map_err(js_error)?)
        .await
        .map_err(js_error)?
        .as_string()
        .unwrap_or_default();

    if !response.ok() {
        return Err(format!("Новости: API HTTP {}: {}", response.status(), body));
    }

    serde_json::from_str(&body)
        .map_err(|_| "Сервер новостей вернул некорректный ответ".to_string())
}

#[cfg(target_arch = "wasm32")]
fn save_api_base(value: Option<&str>) -> Result<(), String> {
    let storage = web_sys::window()
        .and_then(|window| window.local_storage().ok().flatten())
        .ok_or_else(|| "Хранилище браузера недоступно".to_string())?;
    match value {
        Some(base) => storage.set_item(API_BASE_KEY, base),
        None => storage.remove_item(API_BASE_KEY),
    }
    .map_err(|_| "Не удалось сохранить адрес серверного API".to_string())
}

#[cfg(target_arch = "wasm32")]
fn telegram_init_data() -> Option<String> {
    use wasm_bindgen::JsValue;
    use js_sys::Reflect;

    let window = web_sys::window()?;
    let telegram = Reflect::get(window.as_ref(), &JsValue::from_str("Telegram")).ok()?;
    let web_app = Reflect::get(&telegram, &JsValue::from_str("WebApp")).ok()?;
    Reflect::get(&web_app, &JsValue::from_str("initData"))
        .ok()?
        .as_string()
        .filter(|value| !value.trim().is_empty())
}

#[cfg(target_arch = "wasm32")]
fn js_error(value: wasm_bindgen::JsValue) -> String {
    value
        .as_string()
        .unwrap_or_else(|| "Ошибка сетевого запроса".to_string())
}

#[cfg(target_arch = "wasm32")]
async fn api_request<T: serde::de::DeserializeOwned>(
    init_data: &str,
    method: &str,
    path: &str,
    body: Option<String>,
    idempotency_key: Option<String>,
) -> Result<T, String> {
    use wasm_bindgen::{JsCast, JsValue};
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{Request, RequestInit, Response};

    let base = api_base().ok_or_else(|| "API URL не настроен".to_string())?;
    let url = format!("{base}{path}");
    let options = RequestInit::new();
    options.set_method(method);
    if let Some(body) = body {
        options.set_body(&JsValue::from_str(&body));
    }

    let request = Request::new_with_str_and_init(&url, &options).map_err(js_error)?;
    request
        .headers()
        .set("x-tg-init-data", init_data)
        .map_err(js_error)?;
    if idempotency_key.is_some() {
        request
            .headers()
            .set("content-type", "application/json")
            .map_err(js_error)?;
    }
    if let Some(key) = idempotency_key {
        request
            .headers()
            .set("idempotency-key", &key)
            .map_err(js_error)?;
    }

    let window = web_sys::window().ok_or_else(|| "Окно браузера недоступно".to_string())?;
    let response_value = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(js_error)?;
    let response: Response = response_value.dyn_into().map_err(js_error)?;
    let response_text = JsFuture::from(response.text().map_err(js_error)?)
        .await
        .map_err(js_error)?
        .as_string()
        .unwrap_or_default();

    if !response.ok() {
        return Err(format!("API HTTP {}: {}", response.status(), response_text));
    }

    serde_json::from_str(&response_text)
        .map_err(|_| "Сервер вернул некорректный ответ".to_string())
}

#[cfg(target_arch = "wasm32")]
fn idempotency_key(prefix: &str) -> String {
    format!(
        "fd-{prefix}-{}-{}",
        js_sys::Date::now() as u64,
        (js_sys::Math::random() * 1_000_000_000.0) as u64
    )
}

#[cfg(target_arch = "wasm32")]
async fn load_world_events(
    init_data: &str,
    campaign_id: &str,
) -> Result<Vec<WorldEventSummary>, String> {
    api_request(
        init_data,
        "GET",
        &format!("/api/v1/campaigns/{campaign_id}/world/events"),
        None,
        None,
    )
    .await
}

#[cfg(target_arch = "wasm32")]
fn respond_world_event(
    init_data: String,
    campaign_id: String,
    event_id: String,
    response: String,
    set_world_events: WriteSignal<Vec<WorldEventSummary>>,
    set_notice: WriteSignal<Option<String>>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        let body = serde_json::json!({ "response": response }).to_string();
        match api_request::<serde_json::Value>(
            &init_data,
            "POST",
            &format!("/api/v1/campaigns/{campaign_id}/world/events/{event_id}/respond"),
            Some(body),
            Some(idempotency_key("world")),
        )
        .await
        {
            Ok(_) => match load_world_events(&init_data, &campaign_id).await {
                Ok(events) => {
                    set_world_events.set(events);
                    set_notice.set(Some("Реакция сохранена. Мир обработает отложенные последствия при продвижении времени.".into()));
                }
                Err(error) => set_notice.set(Some(error)),
            },
            Err(error) => set_notice.set(Some(error)),
        }
    });
}

#[cfg(target_arch = "wasm32")]
async fn load_eligible_heirs(
    init_data: &str,
    campaign_id: &str,
) -> Result<Vec<EligibleHeir>, String> {
    api_request(
        init_data,
        "GET",
        &format!("/api/v1/campaigns/{campaign_id}/succession/preview"),
        None,
        None,
    )
    .await
}

#[cfg(target_arch = "wasm32")]
fn execute_succession(
    init_data: String,
    campaign_id: String,
    heir_id: String,
    set_campaigns: WriteSignal<Vec<CampaignSummary>>,
    set_selected_detail: WriteSignal<Option<CampaignDetail>>,
    set_world_events: WriteSignal<Vec<WorldEventSummary>>,
    set_eligible_heirs: WriteSignal<Vec<EligibleHeir>>,
    set_season: WriteSignal<Option<SeasonView>>,
    set_match_report: WriteSignal<Option<FixtureMatchView>>,
    set_squad: WriteSignal<Option<CampaignSquadView>>,
    set_starter_ids: WriteSignal<Vec<String>>,
    set_substitute_ids: WriteSignal<Vec<String>>,
    set_lineup_formation: WriteSignal<String>,
    set_notice: WriteSignal<Option<String>>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        let body = serde_json::json!({ "heir_id": heir_id }).to_string();
        match api_request::<serde_json::Value>(
            &init_data,
            "POST",
            &format!("/api/v1/campaigns/{campaign_id}/succession"),
            Some(body),
            Some(idempotency_key("succession")),
        )
        .await
        {
            Ok(_) => {
                match api_request::<CampaignDetail>(
                    &init_data,
                    "GET",
                    &format!("/api/v1/campaigns/{campaign_id}"),
                    None,
                    None,
                )
                .await
                {
                    Ok(detail) => set_selected_detail.set(Some(detail)),
                    Err(error) => {
                        set_notice.set(Some(error));
                        return;
                    }
                }
                match api_request::<Vec<CampaignSummary>>(
                    &init_data,
                    "GET",
                    "/api/v1/campaigns",
                    None,
                    None,
                )
                .await
                {
                    Ok(items) => set_campaigns.set(items),
                    Err(error) => {
                        set_notice.set(Some(error));
                        return;
                    }
                }
                match load_world_events(&init_data, &campaign_id).await {
                    Ok(events) => set_world_events.set(events),
                    Err(error) => {
                        set_notice.set(Some(error));
                        return;
                    }
                }
                refresh_season(
                    init_data.clone(),
                    campaign_id.clone(),
                    set_season,
                    set_match_report,
                    set_notice,
                );
                refresh_squad(
                    init_data,
                    campaign_id,
                    set_squad,
                    set_starter_ids,
                    set_substitute_ids,
                    set_lineup_formation,
                    set_notice,
                );
                set_eligible_heirs.set(Vec::new());
                set_notice.set(Some("Преемник назначен. Кампания продолжена от имени нового главы династии.".into()));
            }
            Err(error) => set_notice.set(Some(error)),
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn refresh_season(
    init_data: String,
    campaign_id: String,
    set_season: WriteSignal<Option<SeasonView>>,
    set_match_report: WriteSignal<Option<FixtureMatchView>>,
    set_notice: WriteSignal<Option<String>>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        match api_request::<SeasonView>(
            &init_data,
            "GET",
            &format!("/api/v1/campaigns/{campaign_id}/season"),
            None,
            None,
        )
        .await
        {
            Ok(season) => {
                set_season.set(Some(season));
                set_match_report.set(None);
            }
            Err(error) => set_notice.set(Some(error)),
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn open_match_report(
    init_data: String,
    campaign_id: String,
    fixture_id: String,
    set_match_report: WriteSignal<Option<FixtureMatchView>>,
    set_notice: WriteSignal<Option<String>>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        match api_request::<FixtureMatchView>(
            &init_data,
            "GET",
            &format!("/api/v1/campaigns/{campaign_id}/fixtures/{fixture_id}"),
            None,
            None,
        )
        .await
        {
            Ok(report) => {
                set_match_report.set(Some(report));
                set_notice.set(None);
            }
            Err(error) => set_notice.set(Some(error)),
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn reload_cloud_campaigns(
    init_data: String,
    set_campaigns: WriteSignal<Vec<CampaignSummary>>,
    set_selected_id: WriteSignal<String>,
    set_selected_detail: WriteSignal<Option<CampaignDetail>>,
    set_world_events: WriteSignal<Vec<WorldEventSummary>>,
    set_eligible_heirs: WriteSignal<Vec<EligibleHeir>>,
    set_season: WriteSignal<Option<SeasonView>>,
    set_match_report: WriteSignal<Option<FixtureMatchView>>,
    set_squad: WriteSignal<Option<CampaignSquadView>>,
    set_starter_ids: WriteSignal<Vec<String>>,
    set_substitute_ids: WriteSignal<Vec<String>>,
    set_lineup_formation: WriteSignal<String>,
    set_notice: WriteSignal<Option<String>>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        match api_request::<Vec<CampaignSummary>>(
            &init_data,
            "GET",
            "/api/v1/campaigns",
            None,
            None,
        )
        .await
        {
            Ok(items) => {
                let mut load_error = None;
                if let Some(first) = items.first() {
                    let campaign_id = first.id.clone();
                    set_selected_id.set(campaign_id.clone());
                    match api_request::<CampaignDetail>(
                        &init_data,
                        "GET",
                        &format!("/api/v1/campaigns/{campaign_id}"),
                        None,
                        None,
                    )
                    .await
                    {
                        Ok(detail) => {
                            let succession_pending = detail.campaign.status == "succession_pending";
                            set_selected_detail.set(Some(detail));
                            if succession_pending {
                                match load_eligible_heirs(&init_data, &campaign_id).await {
                                    Ok(heirs) => set_eligible_heirs.set(heirs),
                                    Err(error) => load_error = Some(error),
                                }
                            } else {
                                set_eligible_heirs.set(Vec::new());
                            }
                        }
                        Err(error) => {
                            set_selected_detail.set(None);
                            set_eligible_heirs.set(Vec::new());
                            load_error = Some(error);
                        }
                    }
                    match load_world_events(&init_data, &campaign_id).await {
                        Ok(events) => set_world_events.set(events),
                        Err(error) => {
                            set_world_events.set(Vec::new());
                            load_error = Some(error);
                        }
                    }
                    refresh_season(
                        init_data.clone(),
                        campaign_id.clone(),
                        set_season,
                        set_match_report,
                        set_notice,
                    );
                    refresh_squad(
                        init_data,
                        campaign_id,
                        set_squad,
                        set_starter_ids,
                        set_substitute_ids,
                        set_lineup_formation,
                        set_notice,
                    );
                } else {
                    set_selected_id.set(String::new());
                    set_selected_detail.set(None);
                    set_world_events.set(Vec::new());
                    set_eligible_heirs.set(Vec::new());
                    set_season.set(None);
                    set_match_report.set(None);
                    set_squad.set(None);
                    set_starter_ids.set(Vec::new());
                    set_substitute_ids.set(Vec::new());
                    set_lineup_formation.set("4-3-3".to_string());
                    load_error = Some("На сервере пока нет кампаний.".to_string());
                }
                set_campaigns.set(items);
                set_notice.set(load_error);
            }
            Err(error) => set_notice.set(Some(error)),
        }
    });
}

#[cfg(target_arch = "wasm32")]
fn refresh_squad(
    init_data: String,
    campaign_id: String,
    set_squad: WriteSignal<Option<CampaignSquadView>>,
    set_starter_ids: WriteSignal<Vec<String>>,
    set_substitute_ids: WriteSignal<Vec<String>>,
    set_lineup_formation: WriteSignal<String>,
    set_notice: WriteSignal<Option<String>>,
) {
    wasm_bindgen_futures::spawn_local(async move {
        match api_request::<CampaignSquadView>(
            &init_data,
            "GET",
            &format!("/api/v1/campaigns/{campaign_id}/squad"),
            None,
            None,
        )
        .await
        {
            Ok(data) => {
                set_starter_ids.set(data.starter_ids.clone());
                set_substitute_ids.set(data.substitute_ids.clone());
                set_lineup_formation.set(data.formation.clone());
                set_squad.set(Some(data));
            }
            Err(error) => {
                set_squad.set(None);
                set_starter_ids.set(Vec::new());
                set_substitute_ids.set(Vec::new());
                set_notice.set(Some(error));
            }
        }
    });
}

#[component]
pub fn DynastyCloudPanel() -> impl IntoView {
    #[cfg(target_arch = "wasm32")]
    let (auth_data, set_auth_data) = signal(None::<String>);
    let (campaigns, set_campaigns) = signal(Vec::<CampaignSummary>::new());
    let (world_events, set_world_events) = signal(Vec::<WorldEventSummary>::new());
    let (eligible_heirs, set_eligible_heirs) = signal(Vec::<EligibleHeir>::new());
    let (season, set_season) = signal(None::<SeasonView>);
    let (match_report, set_match_report) = signal(None::<FixtureMatchView>);
    let (squad, set_squad) = signal(None::<CampaignSquadView>);
    let (starter_ids, set_starter_ids) = signal(Vec::<String>::new());
    let (substitute_ids, set_substitute_ids) = signal(Vec::<String>::new());
    let (lineup_formation, set_lineup_formation) = signal("4-3-3".to_string());
    let (training_target, set_training_target) = signal("team".to_string());
    let (training_focus, set_training_focus) = signal("balanced".to_string());
    let (training_intensity, set_training_intensity) = signal("60".to_string());
    let (lineup_saving, set_lineup_saving) = signal(false);
    let (training_saving, set_training_saving) = signal(false);
    let (selected_id, set_selected_id) = signal(String::new());
    let (selected_detail, set_selected_detail) = signal(None::<CampaignDetail>);
    let (notice, set_notice) = signal::<Option<String>>(None);
    let (api_url, set_api_url) = signal(api_base().unwrap_or_else(|| DEFAULT_API_URL.to_string()));
    let (campaign_creating, set_campaign_creating) = signal(false);
    let (campaign_name, set_campaign_name) = signal("Новая династия".to_string());
    let (founder_name, set_founder_name) = signal("Александр".to_string());
    let (dynasty_name, set_dynasty_name) = signal("Дом Северных".to_string());
    let (club_name, set_club_name) = signal("ФК Север".to_string());
    let (origin, set_origin) = signal("football_family".to_string());
    let (heir_name, set_heir_name) = signal("Михаил".to_string());
    let (heir_age, set_heir_age) = signal("18".to_string());

    #[cfg(not(target_arch = "wasm32"))]
    let _ = (
        set_campaigns, set_selected_detail, set_notice, set_world_events,
        set_eligible_heirs, set_season, set_match_report, set_squad,
        set_starter_ids, set_substitute_ids, set_lineup_formation,
        set_training_target, set_training_focus, set_training_intensity,
        set_lineup_saving, set_training_saving,
    );

    #[cfg(target_arch = "wasm32")]
    {
        if let Some(init_data) = telegram_init_data() {
            set_auth_data.set(Some(init_data.clone()));
            if api_base().is_some() {
                reload_cloud_campaigns(
                    init_data,
                    set_campaigns,
                    set_selected_id,
                    set_selected_detail,
                    set_world_events,
                    set_eligible_heirs,
                    set_season,
                    set_match_report,
                    set_squad,
                    set_starter_ids,
                    set_substitute_ids,
                    set_lineup_formation,
                    set_notice,
                );
            } else {
                set_notice.set(Some(
                    "Введите URL серверного API и нажмите «Сохранить и подключиться».".into(),
                ));
            }
        } else {
            set_notice.set(Some(
                "Откройте карьеру через Telegram Mini App, чтобы подключить сервер и синхронизировать кампании.".into(),
            ));
        }
    }

    let connect_api = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let raw = api_url.get();
            let saved = if raw.trim().is_empty() {
                match save_api_base(None) {
                    Ok(()) => api_base(),
                    Err(error) => {
                        set_notice.set(Some(error));
                        return;
                    }
                }
            } else {
                let Some(normalized) = normalize_api_base(&raw) else {
                    set_notice.set(Some(
                        "Введите HTTPS URL. HTTP разрешён только для localhost.".into(),
                    ));
                    return;
                };
                match save_api_base(Some(&normalized)) {
                    Ok(()) => Some(normalized),
                    Err(error) => {
                        set_notice.set(Some(error));
                        return;
                    }
                }
            };
            set_api_url.set(saved.clone().unwrap_or_default());
            if saved.is_none() {
                set_auth_data.set(None);
                set_notice.set(Some("Адрес API не задан. Введите HTTPS URL или локальный localhost.".into()));
                return;
            }
            let Some(init_data) = telegram_init_data() else {
                set_auth_data.set(None);
                set_notice.set(Some(
                    "Адрес сохранён. Откройте приложение через Telegram Mini App для авторизации.".into(),
                ));
                return;
            };
            set_auth_data.set(Some(init_data.clone()));
            set_selected_detail.set(None);
            set_world_events.set(Vec::new());
            set_eligible_heirs.set(Vec::new());
            set_season.set(None);
            set_match_report.set(None);
            set_squad.set(None);
            set_starter_ids.set(Vec::new());
            set_substitute_ids.set(Vec::new());
            set_lineup_formation.set("4-3-3".to_string());
            set_notice.set(Some("Подключение к серверу…".into()));
            reload_cloud_campaigns(
                init_data,
                set_campaigns,
                set_selected_id,
                set_selected_detail,
                set_world_events,
                set_eligible_heirs,
                set_season,
                set_match_report,
                set_squad,
                set_starter_ids,
                set_substitute_ids,
                set_lineup_formation,
                set_notice,
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            set_notice.set(Some("Подключение серверного API доступно в браузерной сборке.".into()));
        }
    };

    let create_campaign = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let Some(init_data) = auth_data.get() else {
                set_notice.set(Some("Telegram авторизация недоступна.".into()));
                return;
            };
            if campaign_creating.get() {
                return;
            }
            set_campaign_creating.set(true);
            let payload = serde_json::json!({
                "name": campaign_name.get(),
                "mode": "sandbox",
                "origin": origin.get(),
                "founder_name": founder_name.get(),
                "dynasty_name": dynasty_name.get(),
                "club_name": club_name.get()
            });
            let body = match serde_json::to_string(&payload) {
                Ok(value) => value,
                Err(_) => {
                    set_notice.set(Some("Не удалось подготовить новую кампанию.".into()));
                    return;
                }
            };
            set_selected_detail.set(None);
            set_world_events.set(Vec::new());
            set_season.set(None);
            set_match_report.set(None);
            set_squad.set(None);
            set_starter_ids.set(Vec::new());
            set_substitute_ids.set(Vec::new());
            set_lineup_formation.set("4-3-3".to_string());
            let set_campaigns = set_campaigns;
            let set_selected_id = set_selected_id;
            let set_selected_detail = set_selected_detail;
            let set_notice = set_notice;
            let set_campaign_creating = set_campaign_creating;
            let set_world_events = set_world_events;
            let set_squad = set_squad;
            let set_starter_ids = set_starter_ids;
            let set_substitute_ids = set_substitute_ids;
            let set_lineup_formation = set_lineup_formation;
            wasm_bindgen_futures::spawn_local(async move {
                match api_request::<CampaignCreated>(
                    &init_data,
                    "POST",
                    "/api/v1/campaigns",
                    Some(body),
                    Some(idempotency_key("create")),
                )
                .await
                {
                    Ok(created) => {
                        set_selected_id.set(created.id.clone());
                        set_notice.set(Some(format!("Кампания «{}» создана на сервере.", created.name)));
                        match api_request::<CampaignDetail>(
                            &init_data,
                            "GET",
                            &format!("/api/v1/campaigns/{}", created.id),
                            None,
                            None,
                        )
                        .await
                        {
                            Ok(detail) => set_selected_detail.set(Some(detail)),
                            Err(error) => set_notice.set(Some(error)),
                        }
                        match load_world_events(&init_data, &created.id).await {
                            Ok(events) => set_world_events.set(events),
                            Err(error) => set_notice.set(Some(error)),
                        }
                        refresh_season(
                            init_data.clone(),
                            created.id.clone(),
                            set_season,
                            set_match_report,
                            set_notice,
                        );
                        refresh_squad(
                            init_data.clone(),
                            created.id.clone(),
                            set_squad,
                            set_starter_ids,
                            set_substitute_ids,
                            set_lineup_formation,
                            set_notice,
                        );
                        match api_request::<Vec<CampaignSummary>>(
                            &init_data,
                            "GET",
                            "/api/v1/campaigns",
                            None,
                            None,
                        )
                        .await
                        {
                            Ok(items) => set_campaigns.set(items),
                            Err(error) => set_notice.set(Some(error)),
                        }
                    }
                    Err(error) => set_notice.set(Some(error)),
                }
                set_campaign_creating.set(false);
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (
                &campaign_name,
                &founder_name,
                &dynasty_name,
                &club_name,
                &origin,
            );
        }
    };

    let advance_day = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let Some(init_data) = auth_data.get() else {
                set_notice.set(Some("Telegram авторизация недоступна.".into()));
                return;
            };
            let id = selected_id.get();
            if id.is_empty() {
                set_notice.set(Some("Сначала выберите серверную кампанию.".into()));
                return;
            }
            let set_selected_detail = set_selected_detail;
            let set_notice = set_notice;
            wasm_bindgen_futures::spawn_local(async move {
                let body = r#"{"days":1}"#.to_string();
                match api_request::<serde_json::Value>(
                    &init_data,
                    "POST",
                    &format!("/api/v1/campaigns/{id}/time/advance"),
                    Some(body),
                    Some(idempotency_key("day")),
                )
                .await
                {
                    Ok(_) => match api_request::<CampaignDetail>(
                        &init_data,
                        "GET",
                        &format!("/api/v1/campaigns/{id}"),
                        None,
                        None,
                    )
                    .await
                    {
                        Ok(detail) => {
                            let succession_pending = detail.campaign.status == "succession_pending";
                            set_selected_detail.set(Some(detail));
                            if succession_pending {
                                match load_eligible_heirs(&init_data, &id).await {
                                    Ok(heirs) => set_eligible_heirs.set(heirs),
                                    Err(error) => set_notice.set(Some(error)),
                                }
                            } else {
                                set_eligible_heirs.set(Vec::new());
                            }
                            match load_world_events(&init_data, &id).await {
                                Ok(events) => set_world_events.set(events),
                                Err(error) => set_notice.set(Some(error)),
                            }
                            refresh_season(
                                init_data.clone(),
                                id.clone(),
                                set_season,
                                set_match_report,
                                set_notice,
                            );

                            refresh_squad(
                                init_data.clone(),
                                id.clone(),
                                set_squad,
                                set_starter_ids,
                                set_substitute_ids,
                                set_lineup_formation,
                                set_notice,
                            );
                            set_notice.set(Some("Игровой день сохранён на сервере.".into()));
                        }
                        Err(error) => set_notice.set(Some(error)),
                    },
                    Err(error) => set_notice.set(Some(error)),
                }
            });
        }
    };

    let advance_month = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let Some(init_data) = auth_data.get() else {
                set_notice.set(Some("Telegram авторизация недоступна.".into()));
                return;
            };
            let id = selected_id.get();
            if id.is_empty() {
                set_notice.set(Some("Сначала выберите серверную кампанию.".into()));
                return;
            }
            let set_selected_detail = set_selected_detail;
            let set_notice = set_notice;
            wasm_bindgen_futures::spawn_local(async move {
                let body = r#"{"days":31}"#.to_string();
                match api_request::<serde_json::Value>(
                    &init_data,
                    "POST",
                    &format!("/api/v1/campaigns/{id}/time/advance"),
                    Some(body),
                    Some(idempotency_key("month")),
                )
                .await
                {
                    Ok(_) => match api_request::<CampaignDetail>(
                        &init_data,
                        "GET",
                        &format!("/api/v1/campaigns/{id}"),
                        None,
                        None,
                    )
                    .await
                    {
                        Ok(detail) => {
                            let succession_pending = detail.campaign.status == "succession_pending";
                            set_selected_detail.set(Some(detail));
                            if succession_pending {
                                match load_eligible_heirs(&init_data, &id).await {
                                    Ok(heirs) => set_eligible_heirs.set(heirs),
                                    Err(error) => set_notice.set(Some(error)),
                                }
                            } else {
                                set_eligible_heirs.set(Vec::new());
                            }
                            match load_world_events(&init_data, &id).await {
                                Ok(events) => set_world_events.set(events),
                                Err(error) => set_notice.set(Some(error)),
                            }
                            refresh_season(
                                init_data.clone(),
                                id.clone(),
                                set_season,
                                set_match_report,
                                set_notice,
                            );

                            refresh_squad(
                                init_data.clone(),
                                id.clone(),
                                set_squad,
                                set_starter_ids,
                                set_substitute_ids,
                                set_lineup_formation,
                                set_notice,
                            );
                            set_notice.set(Some("Игровое время продвинуто на 31 день.".into()));
                        }
                        Err(error) => set_notice.set(Some(error)),
                    },
                    Err(error) => set_notice.set(Some(error)),
                }
            });
        }
    };

    let add_heir = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let Some(init_data) = auth_data.get() else {
                set_notice.set(Some("Telegram авторизация недоступна.".into()));
                return;
            };
            let id = selected_id.get();
            if id.is_empty() {
                set_notice.set(Some("Сначала выберите серверную кампанию.".into()));
                return;
            }
            let age = match heir_age.get().parse::<i32>() {
                Ok(value) => value,
                Err(_) => {
                    set_notice.set(Some("Возраст наследника должен быть числом.".into()));
                    return;
                }
            };
            let payload = serde_json::json!({
                "name": heir_name.get(),
                "age": age
            });
            let body = match serde_json::to_string(&payload) {
                Ok(value) => value,
                Err(_) => {
                    set_notice.set(Some("Не удалось подготовить наследника.".into()));
                    return;
                }
            };
            let set_selected_detail = set_selected_detail;
            let set_notice = set_notice;
            wasm_bindgen_futures::spawn_local(async move {
                match api_request::<serde_json::Value>(
                    &init_data,
                    "POST",
                    &format!("/api/v1/campaigns/{id}/heirs"),
                    Some(body),
                    Some(idempotency_key("heir")),
                )
                .await
                {
                    Ok(_) => match api_request::<CampaignDetail>(
                        &init_data,
                        "GET",
                        &format!("/api/v1/campaigns/{id}"),
                        None,
                        None,
                    )
                    .await
                    {
                        Ok(detail) => {
                            set_selected_detail.set(Some(detail));
                            set_notice.set(Some("Наследник сохранён на сервере.".into()));
                        }
                        Err(error) => set_notice.set(Some(error)),
                    },
                    Err(error) => set_notice.set(Some(error)),
                }
            });
        }
    };

    let save_lineup = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let Some(init_data) = auth_data.get() else {
                set_notice.set(Some("Telegram авторизация недоступна.".into()));
                return;
            };
            let campaign_id = selected_id.get();
            let Some(squad_data) = squad.get() else {
                set_notice.set(Some("Сначала загрузите серверный состав.".into()));
                return;
            };
            let Some(fixture_id) = squad_data.next_fixture_id else {
                set_notice.set(Some("У клуба нет следующего запланированного матча.".into()));
                return;
            };
            let starters = starter_ids.get();
            let substitutes = substitute_ids.get();
            if starters.len() != 11 || substitutes.len() > 7 {
                set_notice.set(Some("Для заявки выберите 11 игроков основы и не более 7 запасных.".into()));
                return;
            }
            let payload = serde_json::json!({
                "formation": lineup_formation.get(),
                "starter_ids": starters,
                "substitute_ids": substitutes,
            });
            let body = match serde_json::to_string(&payload) {
                Ok(value) => value,
                Err(_) => {
                    set_notice.set(Some("Не удалось подготовить заявку на матч.".into()));
                    return;
                }
            };
            let set_notice = set_notice;
            let set_squad = set_squad;
            let set_starter_ids = set_starter_ids;
            let set_substitute_ids = set_substitute_ids;
            let set_lineup_formation = set_lineup_formation;
            let set_lineup_saving = set_lineup_saving;
            set_lineup_saving.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                match api_request::<serde_json::Value>(
                    &init_data,
                    "POST",
                    &format!("/api/v1/campaigns/{campaign_id}/fixtures/{fixture_id}/lineup"),
                    Some(body),
                    Some(idempotency_key("lineup")),
                )
                .await
                {
                    Ok(_) => {
                        refresh_squad(
                            init_data,
                            campaign_id,
                            set_squad,
                            set_starter_ids,
                            set_substitute_ids,
                            set_lineup_formation,
                            set_notice,
                        );
                        set_notice.set(Some("Стартовый состав и запас сохранены в PostgreSQL.".into()));
                    }
                    Err(error) => set_notice.set(Some(error)),
                }
                set_lineup_saving.set(false);
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            set_notice.set(Some("Сохранение заявки доступно в браузерной сборке.".into()));
        }
    };

    let save_training = move |_| {
        #[cfg(target_arch = "wasm32")]
        {
            let Some(init_data) = auth_data.get() else {
                set_notice.set(Some("Telegram авторизация недоступна.".into()));
                return;
            };
            let Some(squad_data) = squad.get() else {
                set_notice.set(Some("Сначала загрузите серверный состав.".into()));
                return;
            };
            let focus = training_focus.get();
            let player_ids = if training_target.get() == "team" {
                squad_data
                    .players
                    .iter()
                    .filter(|player| focus != "goalkeeping" || player.position == "goalkeeper")
                    .map(|player| player.id.clone())
                    .collect::<Vec<_>>()
            } else {
                vec![training_target.get()]
            };
            if player_ids.is_empty() {
                set_notice.set(Some("Нет подходящих игроков для выбранного типа тренировок.".into()));
                return;
            }
            let intensity = if focus == "recovery" {
                0
            } else {
                match training_intensity.get().parse::<i16>() {
                    Ok(value) if (20..=100).contains(&value) => value,
                    _ => {
                        set_notice.set(Some("Интенсивность должна быть от 20 до 100.".into()));
                        return;
                    }
                }
            };
            let payload = serde_json::json!({
                "player_ids": player_ids,
                "focus": focus,
                "intensity": intensity,
            });
            let body = match serde_json::to_string(&payload) {
                Ok(value) => value,
                Err(_) => {
                    set_notice.set(Some("Не удалось подготовить тренировочный план.".into()));
                    return;
                }
            };
            let campaign_id = selected_id.get();
            let set_notice = set_notice;
            let set_squad = set_squad;
            let set_starter_ids = set_starter_ids;
            let set_substitute_ids = set_substitute_ids;
            let set_lineup_formation = set_lineup_formation;
            let set_training_saving = set_training_saving;
            set_training_saving.set(true);
            wasm_bindgen_futures::spawn_local(async move {
                match api_request::<serde_json::Value>(
                    &init_data,
                    "POST",
                    &format!("/api/v1/campaigns/{campaign_id}/training"),
                    Some(body),
                    Some(idempotency_key("training")),
                )
                .await
                {
                    Ok(result) => {
                        let count = result["assigned_players"].as_u64().unwrap_or(0);
                        refresh_squad(
                            init_data,
                            campaign_id,
                            set_squad,
                            set_starter_ids,
                            set_substitute_ids,
                            set_lineup_formation,
                            set_notice,
                        );
                        set_notice.set(Some(format!("Тренировочный план сохранён для {count} игроков.")));
                    }
                    Err(error) => set_notice.set(Some(error)),
                }
                set_training_saving.set(false);
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            set_notice.set(Some("Сохранение тренировок доступно в браузерной сборке.".into()));
        }
    };

    view! {
        <section class="dynasty-cloud-panel">
            <div class="dynasty-cloud-heading">
                <div>
                    <span>"СЕРВЕРНАЯ КАРЬЕРА"</span>
                    <h2>"Облачные кампании"</h2>
                </div>
                <span class="dynasty-cloud-status">"CLOUD API"</span>
            </div>
            <p class="dynasty-cloud-description">"Облачная кампания хранится на сервере. Адрес API можно задать здесь — он сохраняется в браузере и не содержит секретов."</p>
            {move || notice.get().map(|message| view! {
                <div class="dynasty-cloud-notice" role="status">{message}</div>
            })}
            <div class="dynasty-cloud-connect">
                <label class="dynasty-field">
                    <span>"URL СЕРВЕРНОГО API"</span>
                    <input type="url" maxlength="240" placeholder="https://football-dynasty-api.example.com"
                        prop:value=move || api_url.get()
                        on:input=move |event| set_api_url.set(event_target_value(&event))/>
                </label>
                <button type="button" class="dynasty-primary" on:click=connect_api>
                    "Сохранить и подключиться" <span>"→"</span>
                </button>
            </div>
            <div class="dynasty-cloud-form">
                <label class="dynasty-field">
                    <span>"НАЗВАНИЕ КАМПАНИИ"</span>
                    <input type="text" maxlength="64" prop:value=move || campaign_name.get()
                        on:input=move |event| set_campaign_name.set(event_target_value(&event))/>
                </label>
                <label class="dynasty-field">
                    <span>"ОСНОВАТЕЛЬ"</span>
                    <input type="text" maxlength="80" prop:value=move || founder_name.get()
                        on:input=move |event| set_founder_name.set(event_target_value(&event))/>
                </label>
                <label class="dynasty-field">
                    <span>"ФАМИЛИЯ ДИНАСТИИ"</span>
                    <input type="text" maxlength="64" prop:value=move || dynasty_name.get()
                        on:input=move |event| set_dynasty_name.set(event_target_value(&event))/>
                </label>
                <label class="dynasty-field">
                    <span>"КЛУБ"</span>
                    <input type="text" maxlength="64" prop:value=move || club_name.get()
                        on:input=move |event| set_club_name.set(event_target_value(&event))/>
                </label>
                <label class="dynasty-field">
                    <span>"ПРОИСХОЖДЕНИЕ"</span>
                    <select prop:value=move || origin.get()
                        on:change=move |event| set_origin.set(event_target_value(&event))>
                        <option value="football_family">"Футбольная семья"</option>
                        <option value="entrepreneur">"Предприниматель"</option>
                        <option value="former_player">"Бывший игрок"</option>
                        <option value="agent">"Футбольный агент"</option>
                        <option value="executive">"Спортивный руководитель"</option>
                        <option value="newcomer">"Новичок в футболе"</option>
                    </select>
                </label>
                <button type="button" class="dynasty-primary" on:click=create_campaign disabled=move || campaign_creating.get()>
                    {move || if campaign_creating.get() { "Создаём кампанию…" } else { "Создать облачную кампанию" }} <span>"→"</span>
                </button>
            </div>
            <div class="dynasty-cloud-list">
                <div class="dynasty-cloud-list-heading">
                    <strong>"СОХРАНЁННЫЕ КАМПАНИИ"</strong>
                    <span>{move || campaigns.get().len()}</span>
                </div>
                {move || {
                    let items = campaigns.get();
                    if items.is_empty() {
                        view! { <p class="dynasty-cloud-empty">"На сервере пока нет кампаний."</p> }.into_any()
                    } else {
                        items.into_iter().map(|item| {
                            let id = item.id.clone();
                            let selected = item.id.clone();
                            view! {
                                <button type="button"
                                    class="dynasty-cloud-campaign"
                                    class:active=move || selected_id.get() == selected
                                    on:click=move |_| {
                                        set_selected_id.set(id.clone());
                                        set_selected_detail.set(None);
                                        set_world_events.set(Vec::new());
                                        set_eligible_heirs.set(Vec::new());
                                        set_season.set(None);
                                        set_match_report.set(None);
                                        set_squad.set(None);
                                        set_starter_ids.set(Vec::new());
                                        set_substitute_ids.set(Vec::new());
                                        set_lineup_formation.set("4-3-3".to_string());
                                        #[cfg(target_arch = "wasm32")]
                                        if let Some(init_data) = auth_data.get() {
                                            let campaign_id = id.clone();
                                            let set_selected_detail = set_selected_detail;
                                            let set_notice = set_notice;
                                            wasm_bindgen_futures::spawn_local(async move {
                                                match api_request::<CampaignDetail>(
                                                    &init_data,
                                                    "GET",
                                                    &format!("/api/v1/campaigns/{campaign_id}"),
                                                    None,
                                                    None,
                                                ).await {
                                                    Ok(detail) => {
                                                        let succession_pending = detail.campaign.status == "succession_pending";
                                                        set_selected_detail.set(Some(detail));
                                                        if succession_pending {
                                                            match load_eligible_heirs(&init_data, &campaign_id).await {
                                                                Ok(heirs) => set_eligible_heirs.set(heirs),
                                                                Err(error) => set_notice.set(Some(error)),
                                                            }
                                                        } else {
                                                            set_eligible_heirs.set(Vec::new());
                                                        }
                                                        set_notice.set(None);
                                                    }
                                                    Err(error) => set_notice.set(Some(error)),
                                                }
                                                match load_world_events(&init_data, &campaign_id).await {
                                                    Ok(events) => set_world_events.set(events),
                                                    Err(error) => set_notice.set(Some(error)),
                                                }
                                                refresh_season(
                                                    init_data.clone(),
                                                    campaign_id.clone(),
                                                    set_season,
                                                    set_match_report,
                                                    set_notice,
                                                );
                                                refresh_squad(
                                                    init_data,
                                                    campaign_id.clone(),
                                                    set_squad,
                                                    set_starter_ids,
                                                    set_substitute_ids,
                                                    set_lineup_formation,
                                                    set_notice,
                                                );
                                            });
                                        }
                                    }>
                                    <span><strong>{item.name.clone()}</strong><small>{format!("{} · {}", item.status, item.game_date)}</small></span>
                                    <b>{item.current_year}</b>
                                </button>
                            }
                        }).collect_view().into_any()
                    }
                }}
            </div>
            <div class="dynasty-cloud-events">
                <div class="dynasty-cloud-list-heading">
                    <strong>"СОБЫТИЯ МИРА"</strong>
                    <span>{move || world_events.get().len()}</span>
                </div>
                {move || {
                    let events = world_events.get();
                    if events.is_empty() {
                        view! { <p class="dynasty-cloud-empty">"Новых или известных событий пока нет."</p> }.into_any()
                    } else {
                        events.into_iter().map(|event| {
                            #[cfg(target_arch = "wasm32")]
                            let event_id = event.id.clone();
                            #[cfg(target_arch = "wasm32")]
                            let help_event_id = event_id.clone();
                            #[cfg(target_arch = "wasm32")]
                            let report_event_id = event_id.clone();
                            #[cfg(target_arch = "wasm32")]
                            let ignore_event_id = event_id.clone();
                            let is_respondable = event.event_type == "theft_near_club" && event.state == "known";
                            let title = event.event_type.replace('_', " ");
                            let day = event.game_day;
                            let location = event.location_key.clone();
                            let state = event.state.clone();
                            view! {
                                <article class="dynasty-cloud-event" data-event-id=event.id.clone()>
                                    <div>
                                        <strong>{title}</strong>
                                        <small>{format!("День {day} · {location} · {state}")}</small>
                                    </div>
                                    {if is_respondable {
                                        view! {
                                            <div class="dynasty-cloud-event-actions">
                                                <button type="button" on:click=move |_| {
                                                    #[cfg(target_arch = "wasm32")]
                                                    if let Some(init_data) = auth_data.get() {
                                                        respond_world_event(init_data, selected_id.get(), help_event_id.clone(), "help".into(), set_world_events, set_notice);
                                                    }
                                                }>"Помочь"</button>
                                                <button type="button" on:click=move |_| {
                                                    #[cfg(target_arch = "wasm32")]
                                                    if let Some(init_data) = auth_data.get() {
                                                        respond_world_event(init_data, selected_id.get(), report_event_id.clone(), "report".into(), set_world_events, set_notice);
                                                    }
                                                }>"Сообщить"</button>
                                                <button type="button" on:click=move |_| {
                                                    #[cfg(target_arch = "wasm32")]
                                                    if let Some(init_data) = auth_data.get() {
                                                        respond_world_event(init_data, selected_id.get(), ignore_event_id.clone(), "ignore".into(), set_world_events, set_notice);
                                                    }
                                                }>"Игнорировать"</button>
                                            </div>
                                        }.into_any()
                                    } else {
                                        ().into_any()
                                    }}
                                </article>
                            }
                        }).collect_view().into_any()
                    }
                }}
            </div>
            {move || season.get().map(|season_data| view! {
                <section class="dynasty-cloud-season">
                    <div class="dynasty-cloud-list-heading">
                        <strong>{format!("СЕЗОН {}", season_data.season_year)}</strong>
                        <span>{format!("{} матчей", season_data.fixtures.len())}</span>
                    </div>
                    <div class="dynasty-cloud-standings">
                        <strong>"ТУРНИРНАЯ ТАБЛИЦА"</strong>
                        {season_data.standings.into_iter().map(|standing| {
                            let label = format!(
                                "{} · {} очков · {}-{}-{} · {}:{}",
                                standing.team,
                                standing.points,
                                standing.wins,
                                standing.draws,
                                standing.losses,
                                standing.goals_for,
                                standing.goals_against
                            );
                            let played = standing.played;
                            view! {
                                <p class="dynasty-cloud-standing">
                                    <span>{label}</span>
                                    <small>{format!("Сыграно: {played}")}</small>
                                </p>
                            }
                        }).collect_view()}
                    </div>
                    <div class="dynasty-cloud-fixtures">
                        <strong>"КАЛЕНДАРЬ МАТЧЕЙ"</strong>
                        {season_data.fixtures.into_iter().map(|fixture| {
                            #[cfg(target_arch = "wasm32")]
                            let fixture_id = fixture.id.clone();
                            let score = match (fixture.home_goals, fixture.away_goals) {
                                (Some(home), Some(away)) => format!("{home}:{away}"),
                                _ => "—".to_string(),
                            };
                            let label = format!(
                                "{} тур · {} · {} {} {} · {}",
                                fixture.matchday,
                                fixture.match_date,
                                fixture.home_team,
                                score,
                                fixture.away_team,
                                fixture.status
                            );
                            view! {
                                <button type="button" class="dynasty-cloud-fixture"
                                    data-fixture-id=fixture.id.clone()
                                    on:click=move |_| {
                                        #[cfg(target_arch = "wasm32")]
                                        if let Some(init_data) = auth_data.get() {
                                            open_match_report(
                                                init_data,
                                                selected_id.get(),
                                                fixture_id.clone(),
                                                set_match_report,
                                                set_notice,
                                            );
                                        }
                                    }>
                                    {label}
                                </button>
                            }
                        }).collect_view()}
                    </div>
                </section>
            })}
            {move || match_report.get().map(|report| view! {
                <section class="dynasty-cloud-match-report">
                    <div class="dynasty-cloud-list-heading">
                        <strong>{format!(
                            "{} {}:{} {}",
                            report.fixture.home_team,
                            report.fixture.home_goals.unwrap_or(0),
                            report.fixture.away_goals.unwrap_or(0),
                            report.fixture.away_team
                        )}</strong>
                        <span>{format!("Статус: {}", report.fixture.status)}</span>
                    </div>
                    <div class="dynasty-cloud-match-events">
                        <strong>"ХРОНОЛОГИЯ МАТЧА"</strong>
                        {report.events.into_iter().map(|event| {
                            let team = event.team_name.unwrap_or_default();
                            let player = event.player_name.unwrap_or_default();
                            let related = event.related_player_name.unwrap_or_default();
                            let label = format!("{}′ · {} · {} · {} {}", event.minute, event.event_type, team, player, related);
                            view! { <p>{label}</p> }
                        }).collect_view()}
                    </div>
                    <div class="dynasty-cloud-spatial">
                        <strong>{format!("ПРОСТРАНСТВЕННЫЕ ЭПИЗОДЫ · {}", report.spatial_events.len())}</strong>
                        {report.spatial_events.into_iter().take(8).map(|event| {
                            let label = format!(
                                "{}′ · {} · ({},{}) → ({},{})",
                                event.minute,
                                event.event_type,
                                event.from_x,
                                event.from_y,
                                event.to_x,
                                event.to_y
                            );
                            view! { <p>{label}</p> }
                        }).collect_view()}
                        <small>{format!(
                            "Тепловые карты игроков: {} · точек наблюдения: {}",
                            report.heatmaps.len(),
                            report.heatmaps.iter().map(|heatmap| heatmap.samples).sum::<i32>()
                        )}</small>
                    </div>
                </section>
            })}
            {move || selected_detail.get().map(|detail| view! {
                <div class="dynasty-cloud-selected">
                    <div><span>"АКТИВНАЯ КАМПАНИЯ"</span><strong>{detail.campaign.name.clone()}</strong></div>
                    <p>{format!("{} · сезон {} · {}", detail.campaign.status, detail.campaign.current_year, detail.campaign.game_date)}</p>
                    <div class="dynasty-cloud-actions">
                        <button type="button" on:click=advance_day>"Продвинуть день"</button>
                        <button type="button" on:click=advance_month>"Продвинуть 31 день"</button>
                        <label class="dynasty-cloud-heir">
                            <input type="text" maxlength="80" prop:value=move || heir_name.get()
                                on:input=move |event| set_heir_name.set(event_target_value(&event))/>
                            <input type="number" min="0" max="120" prop:value=move || heir_age.get()
                                on:input=move |event| set_heir_age.set(event_target_value(&event))/>
                            <button type="button" on:click=add_heir>"Добавить наследника"</button>
                        </label>
                    </div>
                    <section class="dynasty-cloud-squad">
                        <div class="dynasty-cloud-list-heading">
                            <strong>"СОСТАВ И ТРЕНИРОВКИ"</strong>
                            <span>{move || squad.get().map(|data| format!("{} · {} игроков · {}", data.team_name, data.players.len(), data.formation)).unwrap_or_else(|| "Состав не загружен".into())}</span>
                        </div>
                        {move || squad.get().map(|data| {
                            let next_fixture = data.next_fixture_id.clone();
                            let fixture_label = season.get().and_then(|season_data| {
                                season_data.fixtures.iter()
                                    .find(|fixture| Some(fixture.id.as_str()) == next_fixture.as_deref())
                                    .map(|fixture| format!("{} · {} — {}", fixture.match_date, fixture.home_team, fixture.away_team))
                            }).unwrap_or_else(|| "Следующий матч не найден в календаре".to_string());
                            let player_options = data.players.iter().map(|player| {
                                view! { <option value=player.id.clone()>{format!("{} · {}", player.full_name, player.position)}</option> }
                            }).collect_view();
                            let player_cards = data.players.into_iter().map(|player| {
                                let player_id = player.id.clone();
                                let status_id = player_id.clone();
                                let click_id = player_id.clone();
                                let details = format!(
                                    "{} · №{} · {} лет · потенциал {}",
                                    player.position,
                                    player.shirt_number,
                                    player.age,
                                    player.potential
                                );
                                let attributes = format!(
                                    "Скорость {} · удар {} · пас {} · защита {} · физика {} · вратарская {} · выносливость {}",
                                    player.pace,
                                    player.shooting,
                                    player.passing,
                                    player.defending,
                                    player.physical,
                                    player.goalkeeping,
                                    player.stamina
                                );
                                let contract = player.contract_until.clone().unwrap_or_else(|| "—".into());
                                let injury = player.injured_until.clone().map(|date| format!("Травма до {date}")).unwrap_or_default();
                                let suspension = player.suspended_until.clone().map(|date| format!("Дисквалификация до {date}")).unwrap_or_default();
                                let training = player.training_focus.clone().unwrap_or_else(|| "не назначена".into());
                                let training_load = player.training_intensity.map(|value| format!("{value}%")).unwrap_or_else(|| "—".into());
                                let commercial = format!(
                                    "Стоимость €{:.2} млн · зарплата €{:.0} тыс./нед.",
                                    player.market_value_minor as f64 / 100_000_000.0,
                                    player.wage_minor as f64 / 100_000.0
                                );
                                let status = format!(
                                    "Мораль {} · усталость {} · контракт до {} · {} · {}",
                                    player.morale,
                                    player.fatigue,
                                    contract,
                                    injury,
                                    suspension
                                );
                                view! {
                                    <article class="dynasty-cloud-player">
                                        <div class="dynasty-cloud-player-main">
                                            <strong>{player.full_name}</strong>
                                            <small>{details}</small>
                                            <small>{attributes}</small>
                                            <small>{commercial}</small>
                                            <small>{status}</small>
                                            <small>{format!("Тренировка: {training} · нагрузка {training_load}")}</small>
                                        </div>
                                        <div class="dynasty-cloud-player-actions">
                                            <span>{move || {
                                                if starter_ids.get().contains(&status_id) {
                                                    "ОСНОВА"
                                                } else if substitute_ids.get().contains(&status_id) {
                                                    "ЗАПАС"
                                                } else {
                                                    "ВНЕ ЗАЯВКИ"
                                                }
                                            }}</span>
                                            <button type="button" on:click=move |_| {
                                                let mut starters = starter_ids.get();
                                                let mut substitutes = substitute_ids.get();
                                                if let Some(index) = starters.iter().position(|id| id == &click_id) {
                                                    starters.remove(index);
                                                    if substitutes.len() < 7 {
                                                        substitutes.push(click_id.clone());
                                                    }
                                                } else if let Some(index) = substitutes.iter().position(|id| id == &click_id) {
                                                    substitutes.remove(index);
                                                    if starters.len() < 11 {
                                                        starters.push(click_id.clone());
                                                    }
                                                } else if starters.len() < 11 {
                                                    starters.push(click_id.clone());
                                                } else if substitutes.len() < 7 {
                                                    substitutes.push(click_id.clone());
                                                } else {
                                                    set_notice.set(Some("Заявка уже заполнена: 11 игроков основы и 7 запасных.".into()));
                                                }
                                                set_starter_ids.set(starters);
                                                set_substitute_ids.set(substitutes);
                                            }>"Переключить заявку"</button>
                                        </div>
                                    </article>
                                }
                            }).collect_view();
                            view! {
                                <div class="dynasty-cloud-squad-controls">
                                    <div class="dynasty-cloud-next-match">
                                        <span>"БЛИЖАЙШИЙ МАТЧ"</span>
                                        <strong>{fixture_label}</strong>
                                    </div>
                                    <div class="dynasty-cloud-lineup-controls">
                                        <label class="dynasty-field">
                                            <span>"ФОРМАЦИЯ"</span>
                                            <select prop:value=move || lineup_formation.get()
                                                on:change=move |event| set_lineup_formation.set(event_target_value(&event))>
                                                <option value="4-3-3">"4-3-3"</option>
                                                <option value="4-4-2">"4-4-2"</option>
                                                <option value="3-5-2">"3-5-2"</option>
                                                <option value="4-2-3-1">"4-2-3-1"</option>
                                                <option value="3-4-3">"3-4-3"</option>
                                            </select>
                                        </label>
                                        <div class="dynasty-cloud-counts">
                                            <span>{move || format!("Основа: {}/11", starter_ids.get().len())}</span>
                                            <span>{move || format!("Запас: {}/7", substitute_ids.get().len())}</span>
                                        </div>
                                        <button type="button" on:click=save_lineup
                                            disabled=move || lineup_saving.get() || squad.get().and_then(|value| value.next_fixture_id).is_none()>
                                            {move || if lineup_saving.get() { "Сохраняем заявку…" } else { "Сохранить заявку на матч" }}
                                        </button>
                                    </div>
                                    <div class="dynasty-cloud-training-controls">
                                        <label class="dynasty-field">
                                            <span>"КОМУ НАЗНАЧИТЬ"</span>
                                            <select prop:value=move || training_target.get()
                                                on:change=move |event| set_training_target.set(event_target_value(&event))>
                                                <option value="team">"Весь состав"</option>
                                                {player_options}
                                            </select>
                                        </label>
                                        <label class="dynasty-field">
                                            <span>"ТИП ТРЕНИРОВКИ"</span>
                                            <select prop:value=move || training_focus.get()
                                                on:change=move |event| set_training_focus.set(event_target_value(&event))>
                                                <option value="balanced">"Сбалансированная"</option>
                                                <option value="finishing">"Завершение"</option>
                                                <option value="passing">"Пас"</option>
                                                <option value="defending">"Оборона"</option>
                                                <option value="physical">"Физическая подготовка"</option>
                                                <option value="goalkeeping">"Вратарская"</option>
                                                <option value="recovery">"Восстановление"</option>
                                            </select>
                                        </label>
                                        <label class="dynasty-field">
                                            <span>{move || if training_focus.get() == "recovery" { "НАГРУЗКА: ВОССТАНОВЛЕНИЕ" } else { "ИНТЕНСИВНОСТЬ, %" }}</span>
                                            <input type="range" min="20" max="100" step="10"
                                                prop:value=move || training_intensity.get()
                                                on:input=move |event| set_training_intensity.set(event_target_value(&event))
                                                disabled=move || training_focus.get() == "recovery"/>
                                        </label>
                                        <button type="button" on:click=save_training disabled=move || training_saving.get()>
                                            {move || if training_saving.get() { "Сохраняем план…" } else { "Сохранить тренировочный план" }}
                                        </button>
                                    </div>
                                </div>
                                <div class="dynasty-cloud-player-list">{player_cards}</div>
                            }.into_any()
                        }).unwrap_or_else(|| view! {
                            <p class="dynasty-cloud-empty">"Состав появится после подключения облачной кампании."</p>
                        }.into_any())}
                    </section>
                    {move || if detail.campaign.status == "succession_pending" {
                        view! {
                            <div class="dynasty-cloud-succession">
                                <strong>"Преемственность династии"</strong>
                                <p>"Выберите совершеннолетнего наследника, чтобы продолжить кампанию."</p>
                                {move || {
                                    let heirs = eligible_heirs.get();
                                    if heirs.is_empty() {
                                        view! { <p class="dynasty-cloud-empty">"Нет доступных совершеннолетних наследников."</p> }.into_any()
                                    } else {
                                        heirs.into_iter().map(|heir| {
                                            #[cfg(target_arch = "wasm32")]
                                            let heir_id = heir.id.clone();
                                            let heir_label = format!("{} · {} лет", heir.full_name, heir.age);
                                            view! {
                                                <button type="button" class="dynasty-cloud-succession-choice" data-heir-id=heir.id.clone()
                                                    on:click=move |_| {
                                                        #[cfg(target_arch = "wasm32")]
                                                        if let Some(init_data) = auth_data.get() {
                                                            execute_succession(
                                                                init_data,
                                                                selected_id.get(),
                                                                heir_id.clone(),
                                                                set_campaigns,
                                                                set_selected_detail,
                                                                set_world_events,
                                                                set_eligible_heirs,
                                                                set_season,
                                                                set_match_report,
                                                                set_squad,
                                                                set_starter_ids,
                                                                set_substitute_ids,
                                                                set_lineup_formation,
                                                                set_notice,
                                                            );
                                                        }
                                                    }>
                                                    {format!("Передать управление: {heir_label}")}
                                                </button>
                                            }
                                        }).collect_view().into_any()
                                    }
                                }}
                            </div>
                        }.into_any()
                    } else {
                        ().into_any()
                    }}

                </div>
            })}
        </section>
    }
}

#[cfg(test)]
mod api_base_tests {
    use super::{normalize_api_base, DEFAULT_API_URL};

    #[test]
    fn accepts_the_verified_railway_api_domain() {
        assert_eq!(
            normalize_api_base(DEFAULT_API_URL),
            Some(DEFAULT_API_URL.to_string())
        );
    }

    #[test]
    fn trims_https_base_and_trailing_slash() {
        assert_eq!(
            normalize_api_base("  https://api.example.test/fd/  "),
            Some("https://api.example.test/fd".to_string())
        );
    }

    #[test]
    fn allows_http_only_for_loopback_development() {
        assert_eq!(
            normalize_api_base("http://localhost:8080"),
            Some("http://localhost:8080".to_string())
        );
        assert_eq!(
            normalize_api_base("http://127.0.0.1:8080"),
            Some("http://127.0.0.1:8080".to_string())
        );
        assert_eq!(normalize_api_base("http://api.example.test"), None);
    }

    #[test]
    fn rejects_credentials_query_and_fragment() {
        assert_eq!(normalize_api_base("https://user:pass@api.example.test"), None);
        assert_eq!(normalize_api_base("https://api.example.test?token=x"), None);
        assert_eq!(normalize_api_base("https://api.example.test#section"), None);
    }

    #[test]
    fn rejects_non_http_schemes_and_blank_values() {
        assert_eq!(normalize_api_base("javascript:alert(1)"), None);
        assert_eq!(normalize_api_base(""), None);
        assert_eq!(normalize_api_base("   "), None);
    }
}
