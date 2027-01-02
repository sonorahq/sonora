//! Sonora for the phone: sonora-core behind a web page.
//!
//! The page draws and decides what is on screen. `commands` hands it every call of the core, `host`
//! tells it what the core reports, and `phone` is what only the system can do.

mod commands;
mod covers;
mod host;
mod pages;
mod phone;
mod saves;
mod suggestions;

use std::sync::Arc;

use sonora_core::Sonora;
use tauri::{Manager as _, RunEvent, WindowEvent};

/// The core, as every command reaches it.
pub struct Core(pub Arc<Sonora>);

/// Starts the app. It returns once the system ends it.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(phone::plugin())
        .register_asynchronous_uri_scheme_protocol("cover", covers::answer)
        .setup(|app| {
            host::start(app.handle())?;
            Ok(())
        })
        .invoke_handler(handler![
            host::started,
            host::queue_now,
            phone::sign_in_page,
            phone::open_url,
            phone::share_text,
            phone::return_here,
            phone::leave,
            phone::bars,
            saves::track_downloads,
            suggestions::suggest_songs,
            saves::saving_folder,
            saves::pick_saving_folder,
            saves::save_songs,
            saves::saves_now,
            saves::cancel_saves,
        ])
        .build(tauri::generate_context!())
        .expect("the app is set up by its own configuration")
        .run(|app, event| {
            // The other devices of a Sonora account are followed only while somebody looks.
            let front = match event {
                RunEvent::Resumed => true,
                RunEvent::WindowEvent {
                    event: WindowEvent::Focused(front),
                    ..
                } => front,
                _ => return,
            };
            if let Some(core) = app.try_state::<Core>() {
                core.0.follow_sonora_account(front);
            }
        });
}
