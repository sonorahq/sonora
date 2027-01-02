//! What only the system can do: its media controls, its browser, its share sheet and web pages beside
//! the app's own. `PhonePlugin.kt` is the other half. Away from Android every call does nothing.

use std::path::Path;

use serde::Serialize;
#[cfg(target_os = "android")]
use serde::{Deserialize, de::DeserializeOwned};
use sonora_core::{Playback, Status, WebSignIn};
use tauri::plugin::TauriPlugin;
use tauri::{AppHandle, Manager as _, State, Wry};

#[cfg(target_os = "android")]
use crate::{Core, pages::APPLE, saves::Saver};

/// The system, as the rest of the app reaches it.
#[derive(Clone)]
pub(crate) struct Phone {
    #[cfg(target_os = "android")]
    handle: tauri::plugin::PluginHandle<Wry>,
}

/// What the media controls show.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NowPlaying {
    title: String,
    artist: String,
    album: String,
    /// The file the cover is in, once it is there.
    art: Option<String>,
    active: bool,
    playing: bool,
    loading: bool,
    position_ms: u64,
    duration_ms: u64,
    has_next: bool,
}

impl NowPlaying {
    pub fn of(playback: &Playback, art: Option<String>) -> Self {
        let track = playback.track.as_ref();
        let text = |read: fn(&sonora_core::Track) -> &String| track.map(read).cloned();
        Self {
            title: text(|track| &track.name).unwrap_or_default(),
            artist: text(|track| &track.artists).unwrap_or_default(),
            album: text(|track| &track.album).unwrap_or_default(),
            art,
            // What plays on another device does not sound here, so it gets no controls here.
            active: track.is_some() && playback.away.is_none(),
            playing: playback.status == Status::Playing,
            loading: playback.status == Status::Loading,
            position_ms: playback.position_ms,
            duration_ms: playback.duration_ms,
            has_next: playback.has_next,
        }
    }
}

/// A folder the listener chose: how the system names it and how they do.
#[derive(Clone, Serialize)]
#[cfg_attr(target_os = "android", derive(Deserialize))]
pub(crate) struct Folder {
    pub tree: String,
    pub name: String,
}

#[cfg(target_os = "android")]
#[derive(Deserialize)]
struct Picked {
    folder: Option<Folder>,
}

/// A page to open out of sight.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    pub id: &'static str,
    pub url: String,
    /// What runs before the page's own scripts.
    pub script: String,
    pub cookie: Option<String>,
    pub cookie_domain: Option<String>,
}

/// What the system reports: a media button, a change of the network or word from a page.
#[cfg(target_os = "android")]
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Report {
    Play,
    Pause,
    Next,
    Previous,
    Seek {
        position_ms: u64,
    },
    /// Something else took the sound, or the headphones came off.
    Interrupted,
    Network {
        reachable: bool,
        metered: bool,
    },
    PageSaid {
        message: String,
    },
    PageLost {
        id: String,
        why: String,
    },
}

/// Registers the Kotlin half and hands it to the app as [`Phone`].
pub(crate) fn plugin() -> TauriPlugin<Wry> {
    tauri::plugin::Builder::new("phone")
        .setup(|app, _api| {
            app.manage(Phone {
                #[cfg(target_os = "android")]
                handle: _api.register_android_plugin("org.sonorahq.mobile", "PhonePlugin")?,
            });
            Ok(())
        })
        .build()
}

#[cfg(target_os = "android")]
impl Phone {
    async fn ask<T: DeserializeOwned>(&self, name: &str, payload: impl Serialize) -> Option<T> {
        let payload = serde_json::to_value(payload).ok()?;
        self.handle
            .run_mobile_plugin_async(name, payload)
            .await
            .inspect_err(|error| log::warn!("phone: {name} failed: {error}"))
            .ok()
    }

    async fn tell(&self, name: &str, payload: impl Serialize) {
        self.ask::<serde_json::Value>(name, payload).await;
    }

    /// Passes what the system reports on to the core, without going through the page, which may
    /// be asleep while music plays.
    pub fn listen(&self, app: AppHandle) {
        // One after the other and in their order, or an early word about the network could come last.
        // They come on the thread that draws, and some of the calls wait for the player.
        let (sender, mut reports) = tokio::sync::mpsc::unbounded_channel();
        let host = app.clone();
        tauri::async_runtime::spawn(async move {
            while let Some(report) = reports.recv().await {
                let Some(core) = host.try_state::<Core>().map(|core| core.0.clone()) else {
                    continue;
                };
                tauri::async_runtime::spawn_blocking(move || take(&core, report))
                    .await
                    .ok();
            }
        });
        let channel = tauri::ipc::Channel::<serde_json::Value>::new(move |body| {
            let report = match body {
                tauri::ipc::InvokeResponseBody::Json(text) => serde_json::from_str(&text).ok(),
                tauri::ipc::InvokeResponseBody::Raw(_) => None,
            };
            if let (Some(Report::Network { reachable, metered }), Some(saver)) =
                (&report, app.try_state::<Saver>())
            {
                saver.link(*reachable, *metered);
            }
            if let Some(report) = report {
                sender.send(report).ok();
            }
            Ok(())
        });
        let phone = self.clone();
        tauri::async_runtime::spawn(async move {
            phone
                .tell("listen", serde_json::json!({ "channel": channel }))
                .await;
        });
    }

    pub async fn now_playing(&self, playing: NowPlaying) {
        self.tell("nowPlaying", playing).await;
    }

    pub async fn volume(&self, percent: u8) {
        self.tell("volume", serde_json::json!({ "percent": percent }))
            .await;
    }

    pub async fn open_page(&self, page: Page) {
        self.tell("openPage", page).await;
    }

    pub async fn run_script(&self, id: &str, script: String) {
        self.tell(
            "runScript",
            serde_json::json!({ "id": id, "script": script }),
        )
        .await;
    }

    pub async fn close_page(&self, id: &str) {
        self.tell("closePage", serde_json::json!({ "id": id }))
            .await;
    }

    pub async fn output(&self, needed: &str) {
        self.tell("output", serde_json::json!({ "needed": needed }))
            .await;
    }

    /// The `Cookie` header a page at `url` is sent.
    pub async fn cookies(&self, url: &str) -> String {
        #[derive(Deserialize)]
        struct Cookies {
            cookies: Option<String>,
        }
        self.ask::<Cookies>("cookies", serde_json::json!({ "url": url }))
            .await
            .and_then(|found| found.cookies)
            .unwrap_or_default()
    }

    /// Shows a sign-in page and answers with the cookies it ended with, or nothing when the listener
    /// closed it. A `fresh` one knows nothing of an account that was signed in before.
    pub async fn sign_in(
        &self,
        web: WebSignIn,
        script: Option<String>,
        fresh: bool,
    ) -> Option<String> {
        #[derive(Deserialize)]
        struct Through {
            cookies: Option<String>,
        }
        let ask = serde_json::json!({
            "url": web.url,
            "landing": web.landing,
            "domain": web.domain,
            "proof": web.proof,
            "agent": web.agent,
            "style": web.style,
            "script": script,
            "fresh": fresh,
        });
        self.ask::<Through>("signIn", ask).await?.cookies
    }

    /// The folder songs are saved in, unless none was chosen or the system took it back.
    pub async fn folder(&self) -> Option<Folder> {
        let found: Option<Picked> = self.ask("folder", serde_json::json!({})).await;
        found?.folder
    }

    /// Lets the listener choose that folder, and answers nothing when they chose none.
    pub async fn pick_folder(&self) -> Option<Folder> {
        let found: Option<Picked> = self.ask("pickFolder", serde_json::json!({})).await;
        found?.folder
    }

    /// The names of the files in `folder` under `tree`, or nothing when the tree is out of reach.
    pub async fn names(&self, tree: &str, folder: Option<&str>) -> Option<Vec<String>> {
        #[derive(Deserialize)]
        struct Names {
            names: Vec<String>,
        }
        let ask = serde_json::json!({ "tree": tree, "folder": folder });
        Some(self.ask::<Names>("names", ask).await?.names)
    }

    /// Copies the file at `path` to `name` in `folder` under `tree`, and makes that folder.
    pub async fn save_file(
        &self,
        tree: &str,
        folder: Option<&str>,
        name: &str,
        path: &Path,
    ) -> bool {
        let ask = serde_json::json!({ "tree": tree, "folder": folder, "name": name, "path": path });
        self.ask::<serde_json::Value>("saveFile", ask)
            .await
            .is_some()
    }

    /// Shows how far saving is and keeps the app awake for it, until `done` reaches `total`.
    pub async fn saving(&self, note: &str, done: u32, total: u32) {
        let ask = serde_json::json!({ "note": note, "done": done, "total": total });
        self.tell("saving", ask).await;
    }

    async fn simple(&self, name: &str, text: String) {
        self.tell(name, serde_json::json!({ "text": text })).await;
    }
}

#[cfg(target_os = "android")]
fn take(core: &sonora_core::Sonora, report: Report) {
    match report {
        Report::Play => drop(core.resume()),
        Report::Pause => drop(core.pause()),
        Report::Next => drop(core.next()),
        Report::Previous => drop(core.previous()),
        Report::Seek { position_ms } => core.seek(position_ms),
        Report::Interrupted => drop(core.stand_aside()),
        Report::Network { reachable, metered } => core.set_network(reachable, metered),
        Report::PageSaid { message } => core.web_player_said(message),
        Report::PageLost { id, why } if id == APPLE => core.web_player_lost(why),
        Report::PageLost { .. } => {}
    }
}

/// Lets the app build and its tests run on a computer, where nothing of this exists.
#[cfg(not(target_os = "android"))]
impl Phone {
    pub fn listen(&self, _: AppHandle) {}
    pub async fn now_playing(&self, _: NowPlaying) {}
    pub async fn volume(&self, _: u8) {}
    pub async fn open_page(&self, _: Page) {}
    pub async fn run_script(&self, _: &str, _: String) {}
    pub async fn close_page(&self, _: &str) {}
    pub async fn output(&self, _: &str) {}
    pub async fn cookies(&self, _: &str) -> String {
        String::new()
    }
    pub async fn sign_in(&self, _: WebSignIn, _: Option<String>, _: bool) -> Option<String> {
        None
    }
    pub async fn folder(&self) -> Option<Folder> {
        None
    }
    pub async fn pick_folder(&self) -> Option<Folder> {
        None
    }
    pub async fn names(&self, _: &str, _: Option<&str>) -> Option<Vec<String>> {
        None
    }
    pub async fn save_file(&self, _: &str, _: Option<&str>, _: &str, _: &Path) -> bool {
        false
    }
    pub async fn saving(&self, _: &str, _: u32, _: u32) {}
    async fn simple(&self, _: &str, _: String) {}
}

/// Shows a service's own sign-in page and answers with its cookies.
#[tauri::command]
pub(crate) async fn sign_in_page(
    phone: State<'_, Phone>,
    web: WebSignIn,
) -> Result<Option<String>, ()> {
    Ok(phone.sign_in(web, None, true).await)
}

/// Opens a page in the listener's browser, over the app.
#[tauri::command]
pub(crate) async fn open_url(phone: State<'_, Phone>, url: String) -> Result<(), ()> {
    phone.simple("openUrl", url).await;
    Ok(())
}

/// Opens the system's share sheet.
#[tauri::command]
pub(crate) async fn share_text(phone: State<'_, Phone>, text: String) -> Result<(), ()> {
    phone.simple("share", text).await;
    Ok(())
}

/// Brings the app back in front of the browser it opened.
#[tauri::command]
pub(crate) async fn return_here(phone: State<'_, Phone>) -> Result<(), ()> {
    phone.simple("returnHere", String::new()).await;
    Ok(())
}

/// Sends the app to the back, as the back gesture does on its first page.
#[tauri::command]
pub(crate) async fn leave(phone: State<'_, Phone>) -> Result<(), ()> {
    phone.simple("leave", String::new()).await;
    Ok(())
}

/// Colours the signs of the system's bars for a `dark` or `light` page under them.
#[tauri::command]
pub(crate) async fn bars(phone: State<'_, Phone>, look: String) -> Result<(), ()> {
    phone.simple("bars", look).await;
    Ok(())
}
