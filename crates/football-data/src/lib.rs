//! Real-world football data domain for Sherlock.
//!
//! Provider parsing is pure and independently testable. Network clients keep
//! upstream failures distinct from a legitimate "no data" response.

pub mod forecast;
pub mod providers;

pub use forecast::{ForecastFit, ForecastInput, ForecastModel, ForecastPrediction, Outcome};
pub use providers::{
    soccerwiki::{Club, Country, PlayerDetail, SoccerWikiClient, SquadPlayer},
    transfermarkt::{MarketValue, SeasonStat, TransfermarktClient},
    wikidata::{WikidataClient, WikidataEntity},
};
