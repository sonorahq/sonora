use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};

use super::Channel;
use super::install::{Held, Install};

const MANIFEST: &str = "staged.json";
/// How long an update may wait for the release's checksum before it is left for another launch.
/// No window is open yet while a launch waits.
const RECHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// An update an earlier run downloaded and prepared in the background, which the next launch
/// puts in place before it opens a window. It is kept as `staged.json` in [`folder`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Staged {
    pub version: String,
    pub channel: Channel,
    /// What [`Held::open`] takes. `None` once a launch tried it and the old version still
    /// started, which leaves that version to the update card.
    pub prepared: Option<PathBuf>,
    /// The checksum the release listed for the asset when it was downloaded.
    #[serde(default)]
    pub checksum: String,
    /// Set by the launch that starts the swap, so the one after can tell it did not take.
    #[serde(default)]
    pub tried: bool,
}

impl Staged {
    pub fn read() -> Option<Self> {
        let bytes = std::fs::read(folder()?.join(MANIFEST)).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    pub fn write(&self) -> Result<()> {
        let folder = folder().context("there is no cache folder to stage the update in")?;
        std::fs::create_dir_all(&folder).context("cannot make the update folder")?;
        let bytes = serde_json::to_vec(self).context("cannot write the staged update")?;
        std::fs::write(folder.join(MANIFEST), bytes).context("cannot keep the staged update")
    }

    /// Whether this is the given version on the given channel, prepared and not tried yet.
    pub fn holds(&self, version: &str, channel: Channel) -> bool {
        self.version == version && self.channel == channel && self.prepared.is_some() && !self.tried
    }

    /// Checks the prepared update once more and holds it for [`Self::begin`]. An update that no
    /// longer matches is deleted, so the next look downloads it again. One whose checksum cannot
    /// be fetched stays for later.
    pub async fn hold(&self, http: &reqwest::Client) -> Result<Held> {
        let prepared = self
            .prepared
            .clone()
            .context("the staged update was already tried")?;
        let checksum = self.trusted_checksum(http).await?;
        tokio::task::spawn_blocking(move || {
            Held::open(&prepared, &checksum).inspect_err(|_| Self::clear())
        })
        .await?
    }

    /// The checksum the prepared file has to have. Windows runs that file as a program, so there
    /// the release is asked again rather than trusting a manifest that lies beside the file. A
    /// nightly that follows nightlies keeps to the manifest, since the checksums of the build it
    /// staged are gone once the next one is published.
    async fn trusted_checksum(&self, http: &reqwest::Client) -> Result<String> {
        let replaced = self.channel == Channel::Nightly && Channel::running() == Channel::Nightly;
        if !cfg!(target_os = "windows") || replaced {
            return Ok(self.checksum.clone());
        }
        let sums = self
            .channel
            .sums(&self.version)
            .context("the staged update has no valid version")?;
        tokio::time::timeout(RECHECK_TIMEOUT, super::listed(http, &sums))
            .await
            .context("the checksums took too long")?
    }

    /// Marks the update as tried, then puts it in place and schedules the new version to start
    /// once this process exits. The caller quits right after a success.
    pub fn begin(mut self, held: &Held) -> Result<()> {
        self.tried = true;
        self.write()?;
        Install::current().swap(held)
    }

    /// Drops the prepared files but keeps the manifest as a note that this version would not go
    /// in by itself, so the update card offers it instead of staging it again.
    pub fn give_up(mut self) {
        Self::clear();
        self.prepared = None;
        self.tried = true;
        if let Err(error) = self.write() {
            log::warn!("updates: cannot note the failed update: {error:#}");
        }
    }

    /// Deletes the staged update, whatever a preparation left beside the running copy and
    /// everything else in the update folder. It never deletes a path the manifest names, since
    /// other programs can write the manifest. A Sonora with administrator rights deletes nothing,
    /// since those programs can also redirect the folder.
    pub fn clear() {
        if Install::current().elevated() {
            return;
        }
        if let Some(beside) = Install::current().beside() {
            super::install::discard(&beside);
        }
        if let Some(folder) = folder() {
            super::install::discard(&folder);
        }
    }
}

/// Where downloads and the staged update's manifest live.
pub(super) fn folder() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("sonora").join("updates"))
}

/// Puts an update an earlier run staged in place and arranges for the new version to start once
/// this process exits. Returns whether it did, in which case the caller exits at once without
/// opening a window. A launch that carries files or links leaves the update for the next one,
/// since the new version would start without them. It may ask GitHub for the update's checksum, so
/// the crypto provider has to be installed first.
pub fn start_staged(carries_items: bool) -> bool {
    let install = Install::current();
    if !install.updates_itself() || install.elevated() {
        return false;
    }
    if !install.stages() {
        if let Some(folder) = folder().filter(|folder| folder.exists()) {
            super::install::discard(&folder);
        }
        return false;
    }
    let Some(staged) = Staged::read() else {
        if let Some(folder) = folder().filter(|folder| folder.exists()) {
            super::install::discard(&folder);
        }
        return false;
    };
    if !super::wanted(staged.channel, &staged.version) {
        Staged::clear();
        return false;
    }
    if carries_items || staged.prepared.is_none() {
        return false;
    }
    if staged.tried {
        log::warn!(
            "updates: {} was put in place on the last launch but did not start",
            staged.version
        );
        staged.give_up();
        return false;
    }
    let version = staged.version.clone();
    let held = match hold(&staged) {
        Ok(held) => held,
        Err(error) => {
            log::warn!("updates: cannot check {version} before installing it: {error:#}");
            return false;
        }
    };
    match staged.clone().begin(&held) {
        Ok(()) => {
            log::info!("updates: installing {version} before starting");
            true
        }
        Err(error) => {
            log::warn!("updates: cannot install {version}: {error:#}");
            staged.give_up();
            false
        }
    }
}

/// Runs [`Staged::hold`] to its end on a runtime of its own, since a launch gets here before the
/// app has one.
fn hold(staged: &Staged) -> Result<Held> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("cannot start a runtime")?
        .block_on(staged.hold(&music::tls::client()))
}
