// Written by mobile/scripts/core.py. Run it again instead of editing this file.
#![allow(clippy::too_many_arguments)]

use std::sync::Arc;

use serde_json::{Value, json};
use tauri::State;
use tauri::ipc::Channel;

use crate::Core;

struct ArtistSink(Channel<Value>);

impl sonora_core::catalogue::ArtistSink for ArtistSink {
    fn more(&self, more: sonora_core::models::ArtistMore) {
        self.0.send(json!({ "kind": "more", "value": more })).ok();
    }
}

struct BrowseSink(Channel<Value>);

impl sonora_core::browse::BrowseSink for BrowseSink {
    fn page(&self, page: sonora_core::browse::BrowseDetail) {
        self.0.send(json!({ "kind": "page", "value": page })).ok();
    }
}

struct HomeSink(Channel<Value>);

impl sonora_core::home::HomeSink for HomeSink {
    fn feed(&self, feed: sonora_core::models::HomeFeed) {
        self.0.send(json!({ "kind": "feed", "value": feed })).ok();
    }
    fn settled(&self, feed: sonora_core::models::HomeFeed) {
        self.0
            .send(json!({ "kind": "settled", "value": feed }))
            .ok();
    }
}

struct LinkPage(Channel<Value>);

impl sonora_core::scrobbling::LinkPage for LinkPage {
    fn approve(&self, url: String) {
        self.0.send(json!({ "kind": "approve", "value": url })).ok();
    }
}

struct LyricsListener(Channel<Value>);

impl sonora_core::lyrics::LyricsListener for LyricsListener {
    fn early(&self, answer: sonora_core::lyrics::LyricsAnswer) {
        self.0
            .send(json!({ "kind": "early", "value": answer }))
            .ok();
    }
}

struct ProfileSink(Channel<Value>);

impl sonora_core::profile::ProfileSink for ProfileSink {
    fn profile(&self, profile: sonora_core::profile::ProfileDetail) {
        self.0
            .send(json!({ "kind": "profile", "value": profile }))
            .ok();
    }
}

struct ReleaseListener(Channel<Value>);

impl sonora_core::releases::ReleaseListener for ReleaseListener {
    fn changed(&self) {
        self.0
            .send(json!({ "kind": "changed", "value": null }))
            .ok();
    }
}

struct SearchSink(Channel<Value>);

impl sonora_core::search::SearchSink for SearchSink {
    fn results(&self, results: sonora_core::models::SearchResults) {
        self.0
            .send(json!({ "kind": "results", "value": results }))
            .ok();
    }
}

struct SignInPrompts(Channel<Value>);

impl sonora_core::session::SignInPrompts for SignInPrompts {
    fn prompt(&self, prompt: sonora_core::session::SignInPrompt) {
        self.0
            .send(json!({ "kind": "prompt", "value": prompt }))
            .ok();
    }
}

#[tauri::command(async)]
pub fn abilities(core: State<'_, Core>, provider: String) -> sonora_core::collections::Abilities {
    core.0.abilities(provider)
}

#[tauri::command(async)]
pub fn accounts(core: State<'_, Core>) -> Vec<sonora_core::session::Account> {
    core.0.accounts()
}

#[tauri::command]
pub async fn add_to_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
    track_ids: Vec<String>,
) -> Result<(), sonora_core::playlists::PlaylistError> {
    core.0.add_to_playlist(provider, id, track_ids).await
}

#[tauri::command]
pub async fn album(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<sonora_core::models::AlbumDetail, sonora_core::CoreError> {
    core.0.album(provider, id).await
}

#[tauri::command]
pub async fn album_more(
    core: State<'_, Core>,
    provider: String,
    id: String,
    artist_id: Option<String>,
) -> Result<sonora_core::models::AlbumMore, sonora_core::CoreError> {
    core.0.album_more(provider, id, artist_id).await
}

#[tauri::command]
pub async fn album_track_ids(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<Vec<String>, sonora_core::CoreError> {
    core.0.album_track_ids(provider, id).await
}

#[tauri::command(async)]
pub fn answer_sign_in(core: State<'_, Core>, slug: String, input: String) {
    core.0.answer_sign_in(slug, input)
}

#[tauri::command]
pub async fn arrange_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
    seen: Vec<String>,
    removed: Vec<String>,
    wanted: Vec<String>,
) -> Result<(), sonora_core::playlists::PlaylistError> {
    core.0
        .arrange_playlist(provider, id, seen, removed, wanted)
        .await
}

#[tauri::command]
pub async fn artist(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<sonora_core::models::ArtistDetail, sonora_core::CoreError> {
    core.0.artist(provider, id).await
}

#[tauri::command]
pub async fn artist_more(
    core: State<'_, Core>,
    provider: String,
    id: String,
    known: Vec<String>,
    album_id: Option<String>,
    sink: Channel<Value>,
) -> Result<sonora_core::models::ArtistMore, sonora_core::CoreError> {
    core.0
        .artist_more(provider, id, known, album_id, Arc::new(ArtistSink(sink)))
        .await
}

#[tauri::command]
pub async fn artist_releases(
    core: State<'_, Core>,
    provider: String,
    id: String,
    first: bool,
) -> Result<sonora_core::opened::ReleasePage, sonora_core::CoreError> {
    core.0.artist_releases(provider, id, first).await
}

#[tauri::command]
pub async fn artist_songs(
    core: State<'_, Core>,
    provider: String,
    id: String,
    wanted: sonora_core::arrange::Arrangement,
) -> Result<sonora_core::library::SongList, sonora_core::CoreError> {
    core.0.artist_songs(provider, id, wanted).await
}

#[tauri::command]
pub async fn ask_sonora_code(
    core: State<'_, Core>,
    server: String,
    email: String,
) -> Result<sonora_core::sonora_account::SonoraEntry, sonora_core::CoreError> {
    core.0.ask_sonora_code(server, email).await
}

#[tauri::command]
pub async fn browse(
    core: State<'_, Core>,
    provider: String,
    page: sonora_core::browse::BrowsePage,
    sink: Channel<Value>,
) -> Result<sonora_core::browse::BrowseDetail, sonora_core::CoreError> {
    core.0
        .browse(provider, page, Arc::new(BrowseSink(sink)))
        .await
}

#[tauri::command(async)]
pub fn cancel_downloads(core: State<'_, Core>, provider: String) -> u32 {
    core.0.cancel_downloads(provider)
}

#[tauri::command(async)]
pub fn cancel_link(core: State<'_, Core>) {
    core.0.cancel_link()
}

#[tauri::command(async)]
pub fn cancel_sign_in(core: State<'_, Core>, slug: String) {
    core.0.cancel_sign_in(slug)
}

#[tauri::command(async)]
pub fn cancel_sleep(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.cancel_sleep()
}

#[tauri::command(async)]
pub fn check_accounts(core: State<'_, Core>) {
    core.0.check_accounts()
}

#[tauri::command(async)]
pub fn choose_device(core: State<'_, Core>, id: Option<i64>) -> sonora_core::player::Playback {
    core.0.choose_device(id)
}

#[tauri::command]
pub async fn choose_identity(
    core: State<'_, Core>,
    slug: String,
    id: String,
) -> Result<Option<sonora_core::session::Account>, sonora_core::CoreError> {
    core.0.choose_identity(slug, id).await
}

#[tauri::command]
pub async fn choose_libraries(
    core: State<'_, Core>,
    slug: String,
    ids: Vec<i64>,
) -> Result<Option<sonora_core::session::Account>, sonora_core::CoreError> {
    core.0.choose_libraries(slug, ids).await
}

#[tauri::command]
pub async fn clear_history(
    core: State<'_, Core>,
    provider: String,
) -> Result<(), sonora_core::CoreError> {
    core.0.clear_history(provider).await
}

#[tauri::command]
pub async fn clear_played(core: State<'_, Core>) -> Result<(), sonora_core::CoreError> {
    core.0.clear_played().await
}

#[tauri::command(async)]
pub fn clear_upcoming(core: State<'_, Core>) {
    core.0.clear_upcoming()
}

#[tauri::command(async)]
pub fn collection_download(
    core: State<'_, Core>,
    provider: String,
    kind: sonora_core::downloads::CollectionKind,
    id: String,
) -> Option<sonora_core::downloads::CollectionDownload> {
    core.0.collection_download(provider, kind, id)
}

#[tauri::command(async)]
pub fn cover_large(core: State<'_, Core>, provider: String, cover: String) -> String {
    core.0.cover_large(provider, cover)
}

#[tauri::command]
pub async fn create_playlist(
    core: State<'_, Core>,
    provider: String,
    name: String,
    track_ids: Vec<String>,
) -> Result<sonora_core::models::Playlist, sonora_core::playlists::PlaylistError> {
    core.0.create_playlist(provider, name, track_ids).await
}

#[tauri::command]
pub async fn delete_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<(), sonora_core::playlists::PlaylistError> {
    core.0.delete_playlist(provider, id).await
}

#[tauri::command(async)]
pub fn device_rows(core: State<'_, Core>) -> Vec<sonora_core::player::far::DeviceRow> {
    core.0.device_rows()
}

#[tauri::command]
pub async fn download_collection(
    core: State<'_, Core>,
    provider: String,
    kind: sonora_core::downloads::CollectionKind,
    id: String,
) -> Result<(), sonora_core::CoreError> {
    core.0.download_collection(provider, kind, id).await
}

#[tauri::command(async)]
pub fn download_settings(core: State<'_, Core>) -> sonora_core::downloads::DownloadSettings {
    core.0.download_settings()
}

#[tauri::command(async)]
pub fn download_tracks(core: State<'_, Core>, provider: String, track_ids: Vec<String>) -> u32 {
    core.0.download_tracks(provider, track_ids)
}

#[tauri::command]
pub async fn download_usage(
    core: State<'_, Core>,
) -> Result<sonora_core::downloads::DownloadUsage, sonora_core::CoreError> {
    core.0.download_usage().await
}

#[tauri::command(async)]
pub fn downloads(core: State<'_, Core>, provider: String) -> sonora_core::downloads::DownloadList {
    core.0.downloads(provider)
}

#[tauri::command(async)]
pub fn downloads_left(core: State<'_, Core>) -> Option<sonora_core::downloads::DownloadsLeft> {
    core.0.downloads_left()
}

#[tauri::command(async)]
pub fn downloads_underway(
    core: State<'_, Core>,
    provider: String,
) -> sonora_core::downloads::DownloadsUnderway {
    core.0.downloads_underway(provider)
}

#[tauri::command(async)]
pub fn draw_curve(core: State<'_, Core>, gains: Vec<f64>, settled: bool) {
    core.0.draw_curve(gains, settled)
}

#[tauri::command]
pub async fn edit_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
    name: Option<String>,
    cover: sonora_core::playlists::CoverChange,
) -> Result<Option<sonora_core::playlists::EditedPlaylist>, sonora_core::playlists::PlaylistError> {
    core.0.edit_playlist(provider, id, name, cover).await
}

#[tauri::command]
pub async fn enter_sonora_account(
    core: State<'_, Core>,
    server: String,
    email: String,
    code: String,
    device: String,
) -> Result<sonora_core::sonora_account::SonoraEntry, sonora_core::CoreError> {
    core.0
        .enter_sonora_account(server, email, code, device)
        .await
}

#[tauri::command]
pub async fn favorite_songs(
    core: State<'_, Core>,
    provider: String,
    wanted: sonora_core::arrange::Arrangement,
) -> Result<sonora_core::library::SongList, sonora_core::CoreError> {
    core.0.favorite_songs(provider, wanted).await
}

#[tauri::command(async)]
pub fn find_songs(
    core: State<'_, Core>,
    provider: String,
    ids: Vec<String>,
    query: String,
) -> Vec<u32> {
    core.0.find_songs(provider, ids, query)
}

#[tauri::command]
pub async fn finish_artist_songs(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<(), sonora_core::CoreError> {
    core.0.finish_artist_songs(provider, id).await
}

#[tauri::command]
pub async fn finish_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<(), sonora_core::CoreError> {
    core.0.finish_playlist(provider, id).await
}

#[tauri::command]
pub async fn folder_playlists(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<Option<Vec<sonora_core::folders::PlaylistRow>>, sonora_core::CoreError> {
    core.0.folder_playlists(provider, id).await
}

#[tauri::command(async)]
pub fn follow_sonora_account(core: State<'_, Core>, front: bool) {
    core.0.follow_sonora_account(front)
}

#[tauri::command]
pub async fn genres(
    core: State<'_, Core>,
    provider: String,
) -> Result<Vec<sonora_core::models::Genre>, sonora_core::CoreError> {
    core.0.genres(provider).await
}

#[tauri::command]
pub async fn grow_releases(
    core: State<'_, Core>,
    provider: String,
    id: String,
    kind: sonora_core::opened::DiscographyKind,
) -> Result<sonora_core::opened::ReleasePage, sonora_core::CoreError> {
    core.0.grow_releases(provider, id, kind).await
}

#[tauri::command]
pub async fn home(
    core: State<'_, Core>,
    provider: String,
    sink: Channel<Value>,
) -> Result<(), sonora_core::CoreError> {
    core.0.home(provider, Arc::new(HomeSink(sink))).await
}

#[tauri::command(async)]
pub fn is_reposted(core: State<'_, Core>, provider: String, track_id: String) -> Option<bool> {
    core.0.is_reposted(provider, track_id)
}

#[tauri::command(async)]
pub fn join_session(core: State<'_, Core>, code: String) {
    core.0.join_session(code)
}

#[tauri::command(async)]
pub fn jump(core: State<'_, Core>, uid: String) -> sonora_core::player::Playback {
    core.0.jump(uid)
}

#[tauri::command(async)]
pub fn kept_accounts(core: State<'_, Core>) -> Vec<sonora_core::session::KeptAccount> {
    core.0.kept_accounts()
}

#[tauri::command(async)]
pub fn kept_album(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Option<sonora_core::models::KeptAlbum> {
    core.0.kept_album(provider, id)
}

#[tauri::command(async)]
pub fn kept_artist(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Option<sonora_core::models::KeptArtist> {
    core.0.kept_artist(provider, id)
}

#[tauri::command(async)]
pub fn kept_browse(
    core: State<'_, Core>,
    provider: String,
    page: sonora_core::browse::BrowsePage,
) -> Option<sonora_core::browse::BrowseDetail> {
    core.0.kept_browse(provider, page)
}

#[tauri::command(async)]
pub fn kept_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
    wanted: sonora_core::arrange::Arrangement,
) -> Option<sonora_core::models::KeptPlaylist> {
    core.0.kept_playlist(provider, id, wanted)
}

#[tauri::command(async)]
pub fn kept_profile(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Option<sonora_core::profile::ProfileDetail> {
    core.0.kept_profile(provider, id)
}

#[tauri::command(async)]
pub fn kept_profile_people(
    core: State<'_, Core>,
    provider: String,
    id: String,
    circle: sonora_core::profile::ProfileCircle,
) -> Option<sonora_core::profile::PeoplePage> {
    core.0.kept_profile_people(provider, id, circle)
}

#[tauri::command]
pub async fn kept_recents(
    core: State<'_, Core>,
    provider: String,
) -> Result<sonora_core::models::PlayLog, sonora_core::CoreError> {
    core.0.kept_recents(provider).await
}

#[tauri::command(async)]
pub fn kept_song(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Option<sonora_core::song::KeptSong> {
    core.0.kept_song(provider, track_id)
}

#[tauri::command(async)]
pub fn kept_waveform(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
    bars: u32,
) -> Option<Vec<f32>> {
    core.0.kept_waveform(provider, track_id, bars)
}

#[tauri::command(async)]
pub fn leads_elsewhere(core: State<'_, Core>, provider: String, text: String) -> bool {
    core.0.leads_elsewhere(provider, text)
}

#[tauri::command(async)]
pub fn leave_session(core: State<'_, Core>) {
    core.0.leave_session()
}

#[tauri::command]
pub async fn leave_sonora_account(core: State<'_, Core>) -> Result<(), sonora_core::CoreError> {
    core.0.leave_sonora_account().await
}

#[tauri::command]
pub async fn library_albums(
    core: State<'_, Core>,
    provider: String,
    wanted: sonora_core::arrange::Arrangement,
) -> Result<sonora_core::library::AlbumList, sonora_core::CoreError> {
    core.0.library_albums(provider, wanted).await
}

#[tauri::command]
pub async fn library_artists(
    core: State<'_, Core>,
    provider: String,
    wanted: sonora_core::arrange::Arrangement,
) -> Result<sonora_core::library::ArtistList, sonora_core::CoreError> {
    core.0.library_artists(provider, wanted).await
}

#[tauri::command]
pub async fn library_ids(
    core: State<'_, Core>,
    provider: String,
) -> Result<sonora_core::collections::LibraryIds, sonora_core::CoreError> {
    core.0.library_ids(provider).await
}

#[tauri::command]
pub async fn library_playlists(
    core: State<'_, Core>,
    provider: String,
    wanted: sonora_core::arrange::Arrangement,
) -> Result<sonora_core::library::PlaylistList, sonora_core::CoreError> {
    core.0.library_playlists(provider, wanted).await
}

#[tauri::command]
pub async fn library_songs(
    core: State<'_, Core>,
    provider: String,
    wanted: sonora_core::arrange::Arrangement,
) -> Result<sonora_core::library::SongList, sonora_core::CoreError> {
    core.0.library_songs(provider, wanted).await
}

#[tauri::command]
pub async fn liked_tracks(
    core: State<'_, Core>,
    provider: String,
    fresh: bool,
) -> Result<Vec<sonora_core::models::Track>, sonora_core::CoreError> {
    core.0.liked_tracks(provider, fresh).await
}

#[tauri::command]
pub async fn link_scrobbler(
    core: State<'_, Core>,
    id: String,
    form: sonora_core::scrobbling::LinkForm,
    first: String,
    second: String,
    page: Channel<Value>,
) -> Result<sonora_core::scrobbling::LinkOutcome, sonora_core::CoreError> {
    core.0
        .link_scrobbler(id, form, first, second, Arc::new(LinkPage(page)))
        .await
}

#[tauri::command]
pub async fn lyrics(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
    early: Channel<Value>,
) -> Result<sonora_core::lyrics::LyricsAnswer, sonora_core::CoreError> {
    core.0
        .lyrics(provider, track_id, Arc::new(LyricsListener(early)))
        .await
}

#[tauri::command(async)]
pub fn lyrics_ahead(core: State<'_, Core>) {
    core.0.lyrics_ahead()
}

#[tauri::command(async)]
pub fn lyrics_preferences(core: State<'_, Core>) -> sonora_core::settings::LyricsPreferences {
    core.0.lyrics_preferences()
}

#[tauri::command(async)]
pub fn move_lyrics_source(core: State<'_, Core>, name: String, gap: u32) {
    core.0.move_lyrics_source(name, gap)
}

#[tauri::command(async)]
pub fn move_upcoming(core: State<'_, Core>, from: u32, gap: u32) {
    core.0.move_upcoming(from, gap)
}

#[tauri::command(async)]
pub fn next(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.next()
}

#[tauri::command]
pub async fn novelty(
    core: State<'_, Core>,
    provider: String,
) -> Result<sonora_core::browse::Novelty, sonora_core::CoreError> {
    core.0.novelty(provider).await
}

#[tauri::command(async)]
pub fn offers_downloads(core: State<'_, Core>, provider: String) -> bool {
    core.0.offers_downloads(provider)
}

#[tauri::command(async)]
pub fn offline_cover(core: State<'_, Core>, address: String) -> Option<String> {
    core.0.offline_cover(address)
}

#[tauri::command]
pub async fn older_plays(
    core: State<'_, Core>,
    provider: String,
) -> Result<sonora_core::models::PlayLog, sonora_core::CoreError> {
    core.0.older_plays(provider).await
}

#[tauri::command]
pub async fn open_library(
    core: State<'_, Core>,
    provider: String,
    refresh: bool,
) -> Result<(), sonora_core::CoreError> {
    core.0.open_library(provider, refresh).await
}

#[tauri::command]
pub async fn open_link(
    core: State<'_, Core>,
    text: String,
) -> Result<sonora_core::links::LinkAnswer, sonora_core::CoreError> {
    core.0.open_link(text).await
}

#[tauri::command(async)]
pub fn pause(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.pause()
}

#[tauri::command(async)]
pub fn play(
    core: State<'_, Core>,
    provider: String,
    track_ids: Vec<String>,
    index: u32,
    origin: Option<sonora_core::player::Origin>,
) -> sonora_core::player::Playback {
    core.0.play(provider, track_ids, index, origin)
}

#[tauri::command(async)]
pub fn play_all(
    core: State<'_, Core>,
    provider: String,
    track_ids: Vec<String>,
    shuffled: bool,
    origin: Option<sonora_core::player::Origin>,
) -> sonora_core::player::Playback {
    core.0.play_all(provider, track_ids, shuffled, origin)
}

#[tauri::command]
pub async fn play_collection(
    core: State<'_, Core>,
    provider: String,
    origin: sonora_core::player::Origin,
    shuffled: bool,
) -> Result<(), sonora_core::CoreError> {
    core.0.play_collection(provider, origin, shuffled).await
}

#[tauri::command(async)]
pub fn play_drawn_curve(core: State<'_, Core>) {
    core.0.play_drawn_curve()
}

#[tauri::command(async)]
pub fn play_known(
    core: State<'_, Core>,
    provider: String,
    origin: sonora_core::player::Origin,
    shuffled: bool,
    known: Vec<String>,
) -> Option<sonora_core::player::Playback> {
    core.0.play_known(provider, origin, shuffled, known)
}

#[tauri::command(async)]
pub fn play_on(
    core: State<'_, Core>,
    provider: String,
    device: sonora_core::connect::PlaybackDevice,
) {
    core.0.play_on(provider, device)
}

#[tauri::command]
pub async fn play_on_this_phone(
    core: State<'_, Core>,
    provider: String,
) -> Result<bool, sonora_core::CoreError> {
    core.0.play_on_this_phone(provider).await
}

#[tauri::command(async)]
pub fn play_preset(core: State<'_, Core>, preset: sonora_core::settings::EqualizerPreset) {
    core.0.play_preset(preset)
}

#[tauri::command(async)]
pub fn playback(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.playback()
}

#[tauri::command]
pub async fn playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<sonora_core::models::PlaylistDetail, sonora_core::CoreError> {
    core.0.playlist(provider, id).await
}

#[tauri::command]
pub async fn playlist_holds(
    core: State<'_, Core>,
    provider: String,
    id: String,
    track_ids: Vec<String>,
) -> Result<Vec<String>, sonora_core::CoreError> {
    core.0.playlist_holds(provider, id, track_ids).await
}

#[tauri::command]
pub async fn playlist_rows(
    core: State<'_, Core>,
    provider: String,
    id: String,
    wanted: sonora_core::arrange::Arrangement,
) -> Result<sonora_core::library::SongList, sonora_core::CoreError> {
    core.0.playlist_rows(provider, id, wanted).await
}

#[tauri::command]
pub async fn playlist_tracks(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<Vec<sonora_core::models::Track>, sonora_core::CoreError> {
    core.0.playlist_tracks(provider, id).await
}

#[tauri::command(async)]
pub fn preferences(core: State<'_, Core>) -> sonora_core::settings::Preferences {
    core.0.preferences()
}

#[tauri::command(async)]
pub fn previous(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.previous()
}

#[tauri::command]
pub async fn profile(
    core: State<'_, Core>,
    provider: String,
    id: String,
    sink: Channel<Value>,
) -> Result<sonora_core::profile::ProfileDetail, sonora_core::CoreError> {
    core.0
        .profile(provider, id, Arc::new(ProfileSink(sink)))
        .await
}

#[tauri::command]
pub async fn profile_people(
    core: State<'_, Core>,
    provider: String,
    id: String,
    circle: sonora_core::profile::ProfileCircle,
    known: u32,
) -> Result<sonora_core::profile::PeoplePage, sonora_core::CoreError> {
    core.0.profile_people(provider, id, circle, known).await
}

#[tauri::command]
pub async fn queue_collection(
    core: State<'_, Core>,
    provider: String,
    origin: sonora_core::player::Origin,
    place: sonora_core::collections::QueuePlace,
) -> Result<sonora_core::collections::QueueAnswer, sonora_core::CoreError> {
    core.0.queue_collection(provider, origin, place).await
}

#[tauri::command(async)]
pub fn queue_tracks(
    core: State<'_, Core>,
    provider: String,
    track_ids: Vec<String>,
    place: sonora_core::collections::QueuePlace,
) -> sonora_core::collections::QueueAnswer {
    core.0.queue_tracks(provider, track_ids, place)
}

#[tauri::command]
pub async fn read_releases(
    core: State<'_, Core>,
    provider: String,
    step: sonora_core::releases::ReleaseStep,
    listener: Channel<Value>,
) -> Result<(), sonora_core::CoreError> {
    core.0
        .read_releases(provider, step, Arc::new(ReleaseListener(listener)))
        .await
}

#[tauri::command]
pub async fn read_reposted(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Result<bool, sonora_core::CoreError> {
    core.0.read_reposted(provider, track_id).await
}

#[tauri::command]
pub async fn recall_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<bool, sonora_core::CoreError> {
    core.0.recall_playlist(provider, id).await
}

#[tauri::command]
pub async fn recents(
    core: State<'_, Core>,
    provider: String,
) -> Result<sonora_core::models::PlayLog, sonora_core::CoreError> {
    core.0.recents(provider).await
}

#[tauri::command]
pub async fn redraw_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<sonora_core::models::Playlist, sonora_core::CoreError> {
    core.0.redraw_playlist(provider, id).await
}

#[tauri::command(async)]
pub fn release_feed(
    core: State<'_, Core>,
    provider: String,
    kinds: Vec<sonora_core::releases::ReleaseFilter>,
) -> sonora_core::releases::ReleaseFeed {
    core.0.release_feed(provider, kinds)
}

#[tauri::command]
pub async fn remove_all_downloads(core: State<'_, Core>) -> Result<(), sonora_core::CoreError> {
    core.0.remove_all_downloads().await
}

#[tauri::command(async)]
pub fn remove_downloaded_collection(
    core: State<'_, Core>,
    provider: String,
    kind: sonora_core::downloads::CollectionKind,
    id: String,
) {
    core.0.remove_downloaded_collection(provider, kind, id)
}

#[tauri::command(async)]
pub fn remove_downloaded_tracks(core: State<'_, Core>, provider: String, track_ids: Vec<String>) {
    core.0.remove_downloaded_tracks(provider, track_ids)
}

#[tauri::command(async)]
pub fn remove_from_history(core: State<'_, Core>, provider: String, track_id: String) {
    core.0.remove_from_history(provider, track_id)
}

#[tauri::command]
pub async fn remove_from_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
    track_ids: Vec<String>,
) -> Result<(), sonora_core::playlists::PlaylistError> {
    core.0.remove_from_playlist(provider, id, track_ids).await
}

#[tauri::command(async)]
pub fn remove_from_session(core: State<'_, Core>, member: String) {
    core.0.remove_from_session(member)
}

#[tauri::command]
pub async fn remove_play(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
    at: i64,
) -> Result<(), sonora_core::CoreError> {
    core.0.remove_play(provider, track_id, at).await
}

#[tauri::command(async)]
pub fn remove_queued(core: State<'_, Core>, uid: String) {
    core.0.remove_queued(uid)
}

#[tauri::command]
pub async fn renew_playlist(
    core: State<'_, Core>,
    provider: String,
    id: String,
) -> Result<(), sonora_core::CoreError> {
    core.0.renew_playlist(provider, id).await
}

#[tauri::command]
pub async fn restore(
    core: State<'_, Core>,
    slug: String,
) -> Result<Option<sonora_core::session::Account>, sonora_core::CoreError> {
    core.0.restore(slug).await
}

#[tauri::command(async)]
pub fn resume(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.resume()
}

#[tauri::command(async)]
pub fn retry_downloads(core: State<'_, Core>, provider: String) {
    core.0.retry_downloads(provider)
}

#[tauri::command]
pub async fn save_session_server(
    core: State<'_, Core>,
    address: String,
) -> Result<sonora_core::player::listening::SessionServerAnswer, sonora_core::CoreError> {
    core.0.save_session_server(address).await
}

#[tauri::command]
pub async fn saved_ids(
    core: State<'_, Core>,
    provider: String,
    fresh: bool,
) -> Result<sonora_core::models::SavedIds, sonora_core::CoreError> {
    core.0.saved_ids(provider, fresh).await
}

#[tauri::command(async)]
pub fn scrobblers(core: State<'_, Core>) -> Vec<sonora_core::scrobbling::Scrobbler> {
    core.0.scrobblers()
}

#[tauri::command(async)]
pub fn scrobbles(core: State<'_, Core>, slug: String) -> bool {
    core.0.scrobbles(slug)
}

#[tauri::command]
pub async fn search(
    core: State<'_, Core>,
    provider: String,
    query: String,
    sink: Channel<Value>,
) -> Result<(), sonora_core::CoreError> {
    core.0
        .search(provider, query, Arc::new(SearchSink(sink)))
        .await
}

#[tauri::command(async)]
pub fn seek(core: State<'_, Core>, position_ms: u64) {
    core.0.seek(position_ms)
}

#[tauri::command]
pub async fn server_libraries(
    core: State<'_, Core>,
    slug: String,
) -> Result<sonora_core::session::ServerLibraries, sonora_core::CoreError> {
    core.0.server_libraries(slug).await
}

#[tauri::command(async)]
pub fn services(core: State<'_, Core>) -> Vec<sonora_core::session::Service> {
    core.0.services()
}

#[tauri::command(async)]
pub fn set_autoplay(core: State<'_, Core>, on: bool) -> sonora_core::player::Playback {
    core.0.set_autoplay(on)
}

#[tauri::command(async)]
pub fn set_block_ai(core: State<'_, Core>, on: bool) {
    core.0.set_block_ai(on)
}

#[tauri::command(async)]
pub fn set_blur_lyrics(core: State<'_, Core>, on: bool) {
    core.0.set_blur_lyrics(on)
}

#[tauri::command(async)]
pub fn set_download_settings(
    core: State<'_, Core>,
    settings: sonora_core::downloads::DownloadSettings,
) {
    core.0.set_download_settings(settings)
}

#[tauri::command(async)]
pub fn set_equalizer(core: State<'_, Core>, on: bool) {
    core.0.set_equalizer(on)
}

#[tauri::command(async)]
pub fn set_gapless(core: State<'_, Core>, on: bool) {
    core.0.set_gapless(on)
}

#[tauri::command]
pub async fn set_in_library(
    core: State<'_, Core>,
    provider: String,
    kind: sonora_core::links::ItemKind,
    id: String,
    present: bool,
) -> Result<(), sonora_core::CoreError> {
    core.0.set_in_library(provider, kind, id, present).await
}

#[tauri::command(async)]
pub fn set_karaoke(core: State<'_, Core>, on: bool) {
    core.0.set_karaoke(on)
}

#[tauri::command(async)]
pub fn set_limiter(core: State<'_, Core>, on: bool) {
    core.0.set_limiter(on)
}

#[tauri::command(async)]
pub fn set_lyrics(core: State<'_, Core>, on: bool) {
    core.0.set_lyrics(on)
}

#[tauri::command(async)]
pub fn set_lyrics_source(core: State<'_, Core>, name: String, on: bool) {
    core.0.set_lyrics_source(name, on)
}

#[tauri::command(async)]
pub fn set_normalisation(core: State<'_, Core>, on: bool) {
    core.0.set_normalisation(on)
}

#[tauri::command(async)]
pub fn set_official_session_server(core: State<'_, Core>, on: bool) {
    core.0.set_official_session_server(on)
}

#[tauri::command]
pub async fn set_playlist_public(
    core: State<'_, Core>,
    provider: String,
    id: String,
    public: bool,
) -> Result<(), sonora_core::playlists::PlaylistError> {
    core.0.set_playlist_public(provider, id, public).await
}

#[tauri::command]
pub async fn set_profile_followed(
    core: State<'_, Core>,
    provider: String,
    id: String,
    followed: bool,
) -> Result<(), sonora_core::CoreError> {
    core.0.set_profile_followed(provider, id, followed).await
}

#[tauri::command(async)]
pub fn set_repeat(
    core: State<'_, Core>,
    repeat: sonora_core::player::Repeat,
) -> sonora_core::player::Playback {
    core.0.set_repeat(repeat)
}

#[tauri::command]
pub async fn set_reposted(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
    reposted: bool,
) -> Result<(), sonora_core::CoreError> {
    core.0.set_reposted(provider, track_id, reposted).await
}

#[tauri::command(async)]
pub fn set_romanized_first(core: State<'_, Core>, on: bool) {
    core.0.set_romanized_first(on)
}

#[tauri::command(async)]
pub fn set_romanized_lyrics(core: State<'_, Core>, on: bool) {
    core.0.set_romanized_lyrics(on)
}

#[tauri::command(async)]
pub fn set_romanized_system(
    core: State<'_, Core>,
    system: sonora_core::settings::WritingSystem,
    on: bool,
) {
    core.0.set_romanized_system(system, on)
}

#[tauri::command]
pub async fn set_saved(
    core: State<'_, Core>,
    provider: String,
    kind: sonora_core::models::SavedKind,
    id: String,
    saved: bool,
) -> Result<(), sonora_core::CoreError> {
    core.0.set_saved(provider, kind, id, saved).await
}

#[tauri::command(async)]
pub fn set_scrobbler(core: State<'_, Core>, id: String, on: bool) {
    core.0.set_scrobbler(id, on)
}

#[tauri::command(async)]
pub fn set_scrobbles(core: State<'_, Core>, slug: String, on: bool) {
    core.0.set_scrobbles(slug, on)
}

#[tauri::command(async)]
pub fn set_scroll_plain_lyrics(core: State<'_, Core>, on: bool) {
    core.0.set_scroll_plain_lyrics(on)
}

#[tauri::command(async)]
pub fn set_shuffle(core: State<'_, Core>, on: bool) -> sonora_core::player::Playback {
    core.0.set_shuffle(on)
}

#[tauri::command(async)]
pub fn set_sonora_remote(core: State<'_, Core>, on: bool) {
    core.0.set_sonora_remote(on)
}

#[tauri::command(async)]
pub fn set_sponsorblock(core: State<'_, Core>, on: bool) {
    core.0.set_sponsorblock(on)
}

#[tauri::command(async)]
pub fn set_stream(
    core: State<'_, Core>,
    kind: String,
    network: sonora_core::settings::StreamNetwork,
    ask: sonora_core::settings::StreamAsk,
) {
    core.0.set_stream(kind, network, ask)
}

#[tauri::command(async)]
pub fn set_tone(core: State<'_, Core>, bass: f64, treble: f64, settled: bool) {
    core.0.set_tone(bass, treble, settled)
}

#[tauri::command]
pub async fn set_track_liked(
    core: State<'_, Core>,
    provider: String,
    id: String,
    liked: bool,
) -> Result<(), sonora_core::CoreError> {
    core.0.set_track_liked(provider, id, liked).await
}

#[tauri::command(async)]
pub fn set_worded_lyrics_first(core: State<'_, Core>, on: bool) {
    core.0.set_worded_lyrics_first(on)
}

#[tauri::command(async)]
pub fn settle_queue(core: State<'_, Core>, undo: u64) {
    core.0.settle_queue(undo)
}

#[tauri::command]
pub async fn share_link(
    core: State<'_, Core>,
    provider: String,
    kind: sonora_core::links::ItemKind,
    id: String,
    universal: bool,
) -> Result<String, sonora_core::CoreError> {
    core.0.share_link(provider, kind, id, universal).await
}

#[tauri::command(async)]
pub fn share_ways(
    core: State<'_, Core>,
    provider: String,
    kind: sonora_core::links::ItemKind,
    id: String,
) -> sonora_core::links::ShareWays {
    core.0.share_ways(provider, kind, id)
}

#[tauri::command(async)]
pub fn show_account(core: State<'_, Core>, slug: Option<String>) {
    core.0.show_account(slug)
}

#[tauri::command]
pub async fn sign_in(
    core: State<'_, Core>,
    slug: String,
    request: sonora_core::session::SignInRequest,
    prompts: Channel<Value>,
) -> Result<sonora_core::session::Account, sonora_core::CoreError> {
    core.0
        .sign_in(slug, request, Arc::new(SignInPrompts(prompts)))
        .await
}

#[tauri::command(async)]
pub fn sign_out(core: State<'_, Core>, slug: String) {
    core.0.sign_out(slug)
}

#[tauri::command]
pub async fn similar_songs(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Result<Vec<sonora_core::models::Track>, sonora_core::CoreError> {
    core.0.similar_songs(provider, track_id).await
}

#[tauri::command(async)]
pub fn sleep_after(core: State<'_, Core>, minutes: u32) -> sonora_core::player::Playback {
    core.0.sleep_after(minutes)
}

#[tauri::command(async)]
pub fn sleep_at_end_of_track(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.sleep_at_end_of_track()
}

#[tauri::command]
pub async fn song(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Result<sonora_core::song::SongDetail, sonora_core::CoreError> {
    core.0.song(provider, track_id).await
}

#[tauri::command]
pub async fn song_audience(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Result<sonora_core::song::SongAudience, sonora_core::CoreError> {
    core.0.song_audience(provider, track_id).await
}

#[tauri::command]
pub async fn song_cover(
    core: State<'_, Core>,
    provider: String,
    cover: String,
    album_id: Option<String>,
) -> Result<Option<String>, sonora_core::CoreError> {
    core.0.song_cover(provider, cover, album_id).await
}

#[tauri::command]
pub async fn song_credits(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Result<Vec<sonora_core::collections::SongCredit>, sonora_core::CoreError> {
    core.0.song_credits(provider, track_id).await
}

#[tauri::command(async)]
pub fn song_features(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> sonora_core::song::SongFeatures {
    core.0.song_features(provider, track_id)
}

#[tauri::command]
pub async fn song_listening(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Result<sonora_core::song::SongListening, sonora_core::CoreError> {
    core.0.song_listening(provider, track_id).await
}

#[tauri::command]
pub async fn song_notes(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Result<sonora_core::song::SongNotes, sonora_core::CoreError> {
    core.0.song_notes(provider, track_id).await
}

#[tauri::command]
pub async fn song_people(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Result<sonora_core::song::SongPeople, sonora_core::CoreError> {
    core.0.song_people(provider, track_id).await
}

#[tauri::command]
pub async fn song_waveform(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
    bars: u32,
) -> Result<Option<Vec<f32>>, sonora_core::CoreError> {
    core.0.song_waveform(provider, track_id, bars).await
}

#[tauri::command(async)]
pub fn sonora_account(core: State<'_, Core>) -> Option<sonora_core::sonora_account::SonoraAccount> {
    core.0.sonora_account()
}

#[tauri::command(async)]
pub fn stand_aside(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.stand_aside()
}

#[tauri::command]
pub async fn start_collection_radio(
    core: State<'_, Core>,
    provider: String,
    origin: sonora_core::player::Origin,
) -> Result<(), sonora_core::CoreError> {
    core.0.start_collection_radio(provider, origin).await
}

#[tauri::command(async)]
pub fn start_radio(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Option<sonora_core::player::Playback> {
    core.0.start_radio(provider, track_id)
}

#[tauri::command(async)]
pub fn start_session(core: State<'_, Core>) {
    core.0.start_session()
}

#[tauri::command(async)]
pub fn step_back(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.step_back()
}

#[tauri::command(async)]
pub fn step_lyrics_scale(core: State<'_, Core>, larger: bool) {
    core.0.step_lyrics_scale(larger)
}

#[tauri::command(async)]
pub fn tell_lyrics(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
    source: Option<String>,
) {
    core.0.tell_lyrics(provider, track_id, source)
}

#[tauri::command(async)]
pub fn toggle_play(core: State<'_, Core>) -> sonora_core::player::Playback {
    core.0.toggle_play()
}

#[tauri::command(async)]
pub fn tone_reach(core: State<'_, Core>) -> f64 {
    core.0.tone_reach()
}

#[tauri::command(async)]
pub fn track_download(
    core: State<'_, Core>,
    provider: String,
    track_id: String,
) -> Option<sonora_core::downloads::DownloadState> {
    core.0.track_download(provider, track_id)
}

#[tauri::command(async)]
pub fn undo_queue(core: State<'_, Core>, undo: u64) {
    core.0.undo_queue(undo)
}

#[tauri::command(async)]
pub fn unlink_scrobbler(core: State<'_, Core>, id: String) {
    core.0.unlink_scrobbler(id)
}

/// Every command of the core beside those named, as the handler Tauri takes.
#[macro_export]
macro_rules! handler {
    ($($own:path),* $(,)?) => {
        tauri::generate_handler![
            $crate::commands::abilities,
            $crate::commands::accounts,
            $crate::commands::add_to_playlist,
            $crate::commands::album,
            $crate::commands::album_more,
            $crate::commands::album_track_ids,
            $crate::commands::answer_sign_in,
            $crate::commands::arrange_playlist,
            $crate::commands::artist,
            $crate::commands::artist_more,
            $crate::commands::artist_releases,
            $crate::commands::artist_songs,
            $crate::commands::ask_sonora_code,
            $crate::commands::browse,
            $crate::commands::cancel_downloads,
            $crate::commands::cancel_link,
            $crate::commands::cancel_sign_in,
            $crate::commands::cancel_sleep,
            $crate::commands::check_accounts,
            $crate::commands::choose_device,
            $crate::commands::choose_identity,
            $crate::commands::choose_libraries,
            $crate::commands::clear_history,
            $crate::commands::clear_played,
            $crate::commands::clear_upcoming,
            $crate::commands::collection_download,
            $crate::commands::cover_large,
            $crate::commands::create_playlist,
            $crate::commands::delete_playlist,
            $crate::commands::device_rows,
            $crate::commands::download_collection,
            $crate::commands::download_settings,
            $crate::commands::download_tracks,
            $crate::commands::download_usage,
            $crate::commands::downloads,
            $crate::commands::downloads_left,
            $crate::commands::downloads_underway,
            $crate::commands::draw_curve,
            $crate::commands::edit_playlist,
            $crate::commands::enter_sonora_account,
            $crate::commands::favorite_songs,
            $crate::commands::find_songs,
            $crate::commands::finish_artist_songs,
            $crate::commands::finish_playlist,
            $crate::commands::folder_playlists,
            $crate::commands::follow_sonora_account,
            $crate::commands::genres,
            $crate::commands::grow_releases,
            $crate::commands::home,
            $crate::commands::is_reposted,
            $crate::commands::join_session,
            $crate::commands::jump,
            $crate::commands::kept_accounts,
            $crate::commands::kept_album,
            $crate::commands::kept_artist,
            $crate::commands::kept_browse,
            $crate::commands::kept_playlist,
            $crate::commands::kept_profile,
            $crate::commands::kept_profile_people,
            $crate::commands::kept_recents,
            $crate::commands::kept_song,
            $crate::commands::kept_waveform,
            $crate::commands::leads_elsewhere,
            $crate::commands::leave_session,
            $crate::commands::leave_sonora_account,
            $crate::commands::library_albums,
            $crate::commands::library_artists,
            $crate::commands::library_ids,
            $crate::commands::library_playlists,
            $crate::commands::library_songs,
            $crate::commands::liked_tracks,
            $crate::commands::link_scrobbler,
            $crate::commands::lyrics,
            $crate::commands::lyrics_ahead,
            $crate::commands::lyrics_preferences,
            $crate::commands::move_lyrics_source,
            $crate::commands::move_upcoming,
            $crate::commands::next,
            $crate::commands::novelty,
            $crate::commands::offers_downloads,
            $crate::commands::offline_cover,
            $crate::commands::older_plays,
            $crate::commands::open_library,
            $crate::commands::open_link,
            $crate::commands::pause,
            $crate::commands::play,
            $crate::commands::play_all,
            $crate::commands::play_collection,
            $crate::commands::play_drawn_curve,
            $crate::commands::play_known,
            $crate::commands::play_on,
            $crate::commands::play_on_this_phone,
            $crate::commands::play_preset,
            $crate::commands::playback,
            $crate::commands::playlist,
            $crate::commands::playlist_holds,
            $crate::commands::playlist_rows,
            $crate::commands::playlist_tracks,
            $crate::commands::preferences,
            $crate::commands::previous,
            $crate::commands::profile,
            $crate::commands::profile_people,
            $crate::commands::queue_collection,
            $crate::commands::queue_tracks,
            $crate::commands::read_releases,
            $crate::commands::read_reposted,
            $crate::commands::recall_playlist,
            $crate::commands::recents,
            $crate::commands::redraw_playlist,
            $crate::commands::release_feed,
            $crate::commands::remove_all_downloads,
            $crate::commands::remove_downloaded_collection,
            $crate::commands::remove_downloaded_tracks,
            $crate::commands::remove_from_history,
            $crate::commands::remove_from_playlist,
            $crate::commands::remove_from_session,
            $crate::commands::remove_play,
            $crate::commands::remove_queued,
            $crate::commands::renew_playlist,
            $crate::commands::restore,
            $crate::commands::resume,
            $crate::commands::retry_downloads,
            $crate::commands::save_session_server,
            $crate::commands::saved_ids,
            $crate::commands::scrobblers,
            $crate::commands::scrobbles,
            $crate::commands::search,
            $crate::commands::seek,
            $crate::commands::server_libraries,
            $crate::commands::services,
            $crate::commands::set_autoplay,
            $crate::commands::set_block_ai,
            $crate::commands::set_blur_lyrics,
            $crate::commands::set_download_settings,
            $crate::commands::set_equalizer,
            $crate::commands::set_gapless,
            $crate::commands::set_in_library,
            $crate::commands::set_karaoke,
            $crate::commands::set_limiter,
            $crate::commands::set_lyrics,
            $crate::commands::set_lyrics_source,
            $crate::commands::set_normalisation,
            $crate::commands::set_official_session_server,
            $crate::commands::set_playlist_public,
            $crate::commands::set_profile_followed,
            $crate::commands::set_repeat,
            $crate::commands::set_reposted,
            $crate::commands::set_romanized_first,
            $crate::commands::set_romanized_lyrics,
            $crate::commands::set_romanized_system,
            $crate::commands::set_saved,
            $crate::commands::set_scrobbler,
            $crate::commands::set_scrobbles,
            $crate::commands::set_scroll_plain_lyrics,
            $crate::commands::set_shuffle,
            $crate::commands::set_sonora_remote,
            $crate::commands::set_sponsorblock,
            $crate::commands::set_stream,
            $crate::commands::set_tone,
            $crate::commands::set_track_liked,
            $crate::commands::set_worded_lyrics_first,
            $crate::commands::settle_queue,
            $crate::commands::share_link,
            $crate::commands::share_ways,
            $crate::commands::show_account,
            $crate::commands::sign_in,
            $crate::commands::sign_out,
            $crate::commands::similar_songs,
            $crate::commands::sleep_after,
            $crate::commands::sleep_at_end_of_track,
            $crate::commands::song,
            $crate::commands::song_audience,
            $crate::commands::song_cover,
            $crate::commands::song_credits,
            $crate::commands::song_features,
            $crate::commands::song_listening,
            $crate::commands::song_notes,
            $crate::commands::song_people,
            $crate::commands::song_waveform,
            $crate::commands::sonora_account,
            $crate::commands::stand_aside,
            $crate::commands::start_collection_radio,
            $crate::commands::start_radio,
            $crate::commands::start_session,
            $crate::commands::step_back,
            $crate::commands::step_lyrics_scale,
            $crate::commands::tell_lyrics,
            $crate::commands::toggle_play,
            $crate::commands::tone_reach,
            $crate::commands::track_download,
            $crate::commands::undo_queue,
            $crate::commands::unlink_scrobbler,
            $($own),*
        ]
    };
}
