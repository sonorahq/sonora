//! Spotify's podcast charts, the Top and Trending shows of a market, as the desktop client's
//! charts page reads them from `podcast-charts-service`.

use anyhow::Result;
use serde::Deserialize;

use crate::{Session, http};

const ENDPOINT: &str = "/podcast-charts-service/v2/charts/hubs";
/// The markets Spotify keeps podcast charts for, as the desktop client lists them.
const MARKETS: [&str; 26] = [
    "us", "ar", "au", "at", "br", "ca", "cl", "co", "dk", "fi", "fr", "de", "in", "id", "ie", "it",
    "jp", "mx", "nz", "no", "ph", "pl", "es", "se", "nl", "gb",
];
/// The market whose charts stand in for one Spotify keeps none for.
const FALLBACK: &str = "us";

/// Which of a market's podcast charts to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartKind {
    Top,
    Trending,
}

/// One chart: its title and its shows, highest ranked first.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Chart {
    pub header: Option<Row>,
    pub body: Vec<Row>,
}

/// A row of the chart, or its header.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Row {
    pub metadata: Option<RowMetadata>,
    pub text: Option<RowText>,
    pub images: Option<RowImages>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RowMetadata {
    pub uri: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RowText {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RowImages {
    pub main: Option<RowImage>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RowImage {
    pub uri: Option<String>,
}

impl Session {
    /// Reads the account market's `kind` podcast chart, or the US one where Spotify keeps none.
    pub async fn podcast_chart(&self, kind: ChartKind) -> Result<Chart> {
        let market = self.account_market().await?.to_ascii_lowercase();
        let market = match MARKETS.contains(&market.as_str()) {
            true => market,
            false => FALLBACK.to_owned(),
        };
        let kind = match kind {
            ChartKind::Top => "top",
            ChartKind::Trending => "trending",
        };
        let path = format!(
            "{ENDPOINT}?page_uri=spotify%3Apodcastcharts%3Achart%3A{kind}%3A{market}&usePodcastV3Charts=true"
        );
        http::get_json(self, &path, reqwest::header::HeaderMap::new()).await
    }
}
