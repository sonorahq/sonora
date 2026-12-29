use gpui::{TestAppContext, TestBackgroundExecutorExt as _};
use music::{InputSource, MusicProvider, PromptSink, ProviderSession, SignIn};

use super::*;

/// A provider with no session or playback engine.
struct NoProvider;

#[async_trait::async_trait]
impl MusicProvider for NoProvider {
    fn name(&self) -> &'static str {
        "Fixture"
    }
    fn slug(&self) -> &'static str {
        "fixture"
    }
    fn sign_in_options(&self) -> Vec<SignIn> {
        Vec::new()
    }
    fn stored(&self) -> bool {
        false
    }
    async fn restore(&self) -> Result<Option<ProviderSession>> {
        Ok(None)
    }
    async fn sign_in(&self, _: SignIn, _: PromptSink, _: InputSource) -> Result<ProviderSession> {
        anyhow::bail!("no account in the storage fixture")
    }
    fn sign_out(&self) {}
}

#[gpui::test]
fn storage_polls_do_not_cancel_deletions(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let _ = rustls::crypto::ring::default_provider().install_default();
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let downloads = root.path().join("downloads");
    let cached = cache.join("stored");
    let downloaded = downloads.join("stored");
    let populate = || {
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::create_dir_all(&downloads).unwrap();
        std::fs::write(&cached, [0; 4]).unwrap();
        std::fs::write(&downloaded, [0; 8]).unwrap();
    };
    let settings = cx.new(|_| AppSettings::kept_in(root.path()));
    let session = cx.new(|cx| {
        Session::new(
            Vec::new(),
            Arc::new(NoProvider),
            settings.clone(),
            Io::new().unwrap(),
            cx,
        )
    });
    let queue = cx.new(|cx| Queue::new(session.clone(), settings.clone(), cx));
    let equalizer = cx.new(|cx| Equalizer::new(settings.clone(), cx));
    let vault = Arc::new(Vault::new(cache.clone(), downloads.clone(), 1024));
    let playback = cx.new(|cx| {
        Playback::with_vault(
            session,
            queue,
            settings,
            &equalizer,
            vault,
            Task::ready(()),
            cx,
        )
    });

    populate();
    playback.update(cx, |playback, cx| playback.measure_storage(cx));
    cx.run_until_parked();
    assert_eq!(
        playback.read_with(cx, |playback, _| playback.usage()),
        Some((4, 8))
    );

    playback.update(cx, |playback, cx| {
        playback.clear_cache(cx);
        playback.measure_storage(cx);
    });
    cx.run_until_parked();
    assert!(!cached.exists(), "the poll canceled Clear cache");
    assert!(downloaded.exists(), "Clear cache removed a download");
    assert_eq!(
        playback.read_with(cx, |playback, _| playback.usage()),
        Some((0, 8))
    );

    populate();
    playback.update(cx, |playback, cx| {
        playback.remove_downloads(cx);
        playback.measure_storage(cx);
    });
    cx.run_until_parked();
    assert!(cached.exists(), "Remove downloads cleared the cache");
    assert!(!downloaded.exists(), "the poll canceled Remove downloads");
    assert_eq!(
        playback.read_with(cx, |playback, _| playback.usage()),
        Some((4, 0))
    );

    populate();
    playback.update(cx, |playback, cx| {
        playback.measure_storage(cx);
        playback.remove_downloads(cx);
        playback.clear_cache(cx);
        playback.measure_storage(cx);
    });
    cx.run_until_parked();
    assert!(!cached.exists() && !downloaded.exists());
    assert_eq!(
        playback.read_with(cx, |playback, _| playback.usage()),
        Some((0, 0))
    );
}
