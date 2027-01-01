mod chrome;
mod mini_player;
mod root;
mod screens;
mod shared;
mod shells;

pub use chrome::ToastStack;
#[cfg(target_os = "macos")]
pub use chrome::traffic_lights;
pub use chrome::IslandWindow;
pub use mini_player::MiniPlayer;
pub use root::Root;
use screens::artist::ArtistView;
use screens::artist_songs::ArtistSongsView;
use screens::detail::DetailView;
use screens::equalizer::EqualizerView;
use screens::folder::FolderView;
use screens::genre::GenreView;
use screens::history::HistoryView;
use screens::home::HomeView;
pub use screens::library::LibraryView;
pub use screens::login::LoginView;
use screens::releases::ReleasesView;
pub use screens::settings::SettingsView;
use screens::song::SongView;
use screens::stats::StatsView;
use screens::user::{PeopleView, UserView};
use shared::adaptive::Adaptive;
use shells::fullscreen::FullscreenView;

/// The binary supplies the debug badge's branch so a new checkout can reuse the compiled views.
pub struct BuildBranch(pub &'static str);

impl gpui::Global for BuildBranch {}
