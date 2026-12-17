use anyhow::{Context as _, Result, ensure};
use apple::AppleProvider;
use music::{GenreItem, MusicProvider as _, features::PersonalStations};
use std::collections::HashSet;

#[tokio::test]
#[ignore = "advances a station through the stored Apple Music session"]
async fn apple_personal_stations_offer_more_playable_songs() -> Result<()> {
    rustls::crypto::ring::default_provider()
        .install_default()
        .ok();
    let session = AppleProvider::new()
        .restore()
        .await?
        .context("no stored Apple Music session")?;
    let stations = session
        .features
        .get::<dyn PersonalStations>()
        .context("no station support")?;
    let home = session.api.home().await?;
    let card = home
        .sections
        .iter()
        .flat_map(|section| &section.items)
        .chain(&home.listen_again)
        .find_map(|item| match item {
            GenreItem::Station(card) => Some(card),
            _ => None,
        })
        .context("no track-based stations on Home")?;
    let id = card.id.as_str();
    let first = stations.station_page(id).await?;
    let second = stations.station_page(id).await?;
    let ids: HashSet<_> = first.iter().filter_map(|song| song.provider_id()).collect();
    let fresh = second
        .iter()
        .filter_map(|song| song.provider_id())
        .filter(|id| !ids.contains(id))
        .count();
    ensure!(!ids.is_empty() && fresh > 0, "station failed to advance");
    ensure!(
        first
            .iter()
            .chain(&second)
            .all(|song| song.playable && song.provider_id().is_some()),
        "station returned an unplayable song"
    );
    Ok(())
}
