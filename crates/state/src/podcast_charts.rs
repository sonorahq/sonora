use std::time::{Duration, Instant};

use gpui::{Context, Entity, Task};
use music::PodcastChart;
use music::features::PodcastCharts as ChartSource;

use crate::{Io, Session, SessionEvent, Shelf, join};

/// How long a failed read waits before a page showing the charts may ask again.
const RETRY: Duration = Duration::from_secs(60);

/// The podcast charts of the signed-in provider, read once when the Podcasts page first asks,
/// so a listener can find shows they do not follow yet.
pub struct PodcastCharts {
    session: Entity<Session>,
    charts: Vec<PodcastChart>,
    loading: Option<Task<()>>,
    /// Whether a read was made for this sign-in, so a failed one is not retried every frame.
    asked: bool,
    /// When the last read failed, so a later page may try again after [`RETRY`].
    failed: Option<Instant>,
}

impl PodcastCharts {
    pub fn new(session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&session, |this, _, event, cx| {
            if matches!(event, SessionEvent::SignedOut | SessionEvent::SignedIn) {
                this.charts.clear();
                this.loading = None;
                this.asked = false;
                this.failed = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            session,
            charts: Vec::new(),
            loading: None,
            asked: false,
            failed: None,
        }
    }

    /// The charts read so far, empty until they arrive or where the provider keeps none.
    pub fn charts(&self) -> &[PodcastChart] {
        &self.charts
    }

    /// Whether the provider keeps podcast charts at all.
    pub fn offered(&self, cx: &gpui::App) -> bool {
        self.session
            .read(cx)
            .features_of(Shelf::Streaming)
            .has::<dyn ChartSource>()
    }

    /// Reads the charts the first time a page shows them, and again a while after a failure.
    pub fn want(&mut self, cx: &mut Context<Self>) {
        let retry = self.failed.is_some_and(|failed| failed.elapsed() >= RETRY);
        if self.asked && !retry {
            return;
        }
        self.failed = None;
        let Some(source) = self
            .session
            .read(cx)
            .features_of(Shelf::Streaming)
            .get::<dyn ChartSource>()
        else {
            return;
        };
        self.asked = true;
        let io = Io::global(cx);
        self.loading = Some(cx.spawn(async move |this, cx| {
            let found = join(io.spawn(async move { source.podcast_charts().await })).await;
            this.update(cx, |this, cx| {
                match found {
                    Ok(charts) => this.charts = charts,
                    Err(error) => {
                        log::warn!("podcast charts: {error:#}");
                        this.failed = Some(Instant::now());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }
}
