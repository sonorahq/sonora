//! SequenceProxy context and page messages.

use std::collections::{HashMap, HashSet};

use anyhow::{Context as _, Result};
use bytes::Bytes;

use crate::{Session, http};

use super::connect_state::{ContextPage, ContextTrack};

const MAX_PAGES: usize = 40;
const RESOLVE_CONTEXT: &str =
    "/sequence-proxy/spotify.sequenceproxy.v1.SequenceProxyService/ResolveContext";
const RESOLVE_PAGE: &str =
    "/sequence-proxy/spotify.sequenceproxy.v1.SequenceProxyService/ResolvePage";

/// A batch of context queries and the device making them.
#[derive(prost::Message)]
struct ContextRequest {
    #[prost(message, repeated, tag = "1")]
    pub queries: Vec<Query>,
    #[prost(message, optional, tag = "2")]
    pub client: Option<Client>,
}

/// Identifies a context by its Spotify URI, with the state Spotify returned for it.
#[derive(Clone, prost::Message)]
struct Query {
    #[prost(string, tag = "1")]
    pub context_id: String,
    #[prost(message, optional, tag = "3")]
    pub state: Option<QueryState>,
}

/// The opaque state a stateful context such as the DJ hands back with its first page. Its
/// pages resolve only when it comes back with them, since it names the listening session.
#[derive(Clone, prost::Message)]
struct QueryState {
    /// An encoded `ContextState`, kept as Spotify sent it.
    #[prost(bytes = "bytes", optional, tag = "1")]
    pub state: Option<Bytes>,
}

/// Client identity sent with a context request.
#[derive(prost::Message)]
struct Client {
    #[prost(message, optional, tag = "1")]
    pub device: Option<Device>,
}

/// Identifies the Spotify Connect device resolving the context.
#[derive(prost::Message)]
struct Device {
    #[prost(string, tag = "2")]
    pub device_id: String,
}

/// Context results keyed by the zero-based query index.
#[derive(prost::Message)]
struct ContextResponse {
    #[prost(map = "uint32, message", tag = "1")]
    pub results: HashMap<u32, ContextResult>,
}

/// A resolved context or a per-query service error.
#[derive(PartialEq, prost::Message)]
struct ContextResult {
    /// Encoded service error. The nested schema is unverified.
    #[prost(bytes = "bytes", optional, tag = "1")]
    pub error: Option<Bytes>,
    #[prost(message, optional, tag = "2")]
    pub context: Option<Context>,
    /// An encoded `ContextState`, which page requests for this context echo.
    #[prost(bytes = "bytes", optional, tag = "4")]
    pub state: Option<Bytes>,
    /// Children Spotify resolved ahead, keyed by their occurrence id, such as the DJ's spoken
    /// links.
    #[prost(map = "string, message", tag = "6")]
    pub preloaded: HashMap<String, ContextResult>,
}

/// The inline or paginated sequence for a context.
#[derive(PartialEq, prost::Message)]
struct Context {
    // #[prost(bytes, optional, tag = "1")]
    // pub attributes: Option<Vec<u8>>,
    #[prost(message, optional, tag = "2")]
    pub metadata: Option<Metadata>,
    #[prost(message, optional, tag = "3")]
    pub timeline_behavior: Option<TimelineBehavior>,
    #[prost(message, optional, tag = "7")]
    pub sequence: Option<Sequence>,
    #[prost(message, optional, tag = "8")]
    pub paged_sequence: Option<PagedSequence>,
    #[prost(message, optional, tag = "9")]
    pub chain_sequence: Option<ChainSequence>,
    #[prost(message, optional, tag = "10")]
    pub timeline: Option<Timeline>,
}

/// The media a child plays, span by span.
#[derive(PartialEq, prost::Message)]
struct Timeline {
    #[prost(message, repeated, tag = "1")]
    pub spans: Vec<Timespan>,
}

/// One stretch of a timeline. Only generated audio, the speech Spotify synthesises, is read.
#[derive(PartialEq, prost::Message)]
struct Timespan {
    #[prost(message, optional, tag = "12")]
    pub generated_audio: Option<GeneratedAudio>,
}

/// Audio Spotify generates on request, named by an opaque media id.
#[derive(PartialEq, prost::Message)]
struct GeneratedAudio {
    #[prost(bytes = "bytes", tag = "4")]
    pub media_id: Bytes,
}

/// An ordered list of occurrences in the context.
#[derive(PartialEq, prost::Message)]
struct Sequence {
    #[prost(message, repeated, tag = "1")]
    pub children: Vec<Child>,
}

/// How Spotify reports the timeline a context or child came from.
#[derive(Clone, PartialEq, prost::Message)]
struct TimelineBehavior {
    #[prost(message, optional, tag = "2")]
    pub reporting: Option<Reporting>,
}

/// The reporting identity Spotify expects on stream events for a played item.
#[derive(Clone, PartialEq, prost::Message)]
struct Reporting {
    #[prost(string, tag = "2")]
    pub decision_id: String,
    #[prost(string, tag = "4")]
    pub sequence_provider_id: String,
}

/// A child context and the occurrence ID Spotify assigns it in this sequence.
#[derive(PartialEq, prost::Message)]
struct Child {
    #[prost(string, tag = "1")]
    pub context_id: String,
    #[prost(string, tag = "2")]
    pub uid: String,
    #[prost(message, optional, tag = "8")]
    pub timeline_behavior: Option<TimelineBehavior>,
    #[prost(message, optional, tag = "9")]
    pub metadata: Option<Metadata>,
}

/// String metadata for a resolved context or a child occurrence.
#[derive(PartialEq, prost::Message)]
struct Metadata {
    #[prost(map = "string, string", tag = "1")]
    pub values: HashMap<String, String>,
}

/// A sequence with its pages listed in playback order.
#[derive(PartialEq, prost::Message)]
struct PagedSequence {
    #[prost(message, repeated, tag = "1")]
    pub pages: Vec<Page>,
}

/// The first page and continuation of a linked sequence.
#[derive(PartialEq, prost::Message)]
struct ChainSequence {
    #[prost(message, optional, tag = "1")]
    pub page: Option<Page>,
    #[prost(bytes = "bytes", tag = "3")]
    pub next_page_id: Bytes,
}

/// An ordered page whose ID can be resolved when its children are omitted.
#[derive(PartialEq, prost::Message)]
struct Page {
    #[prost(bytes = "bytes", tag = "1")]
    pub page_id: Bytes,
    #[prost(message, repeated, tag = "2")]
    pub children: Vec<Child>,
}

/// A batch of page queries and the device making them.
#[derive(prost::Message)]
struct PageRequest {
    #[prost(message, repeated, tag = "1")]
    pub queries: Vec<PageQuery>,
    #[prost(message, optional, tag = "2")]
    pub client: Option<Client>,
}

/// An opaque page ID paired with its context.
#[derive(prost::Message)]
struct PageQuery {
    #[prost(bytes = "bytes", tag = "1")]
    pub page_id: Bytes,
    #[prost(message, optional, tag = "2")]
    pub context_query: Option<Query>,
}

/// Page results keyed by the zero-based query index.
#[derive(prost::Message)]
struct PageResponse {
    #[prost(map = "uint32, message", tag = "1")]
    pub results: HashMap<u32, PageResult>,
}

/// The page's children and the next ID for a linked sequence.
#[derive(PartialEq, prost::Message)]
struct PageResult {
    /// Encoded service error. The nested schema is unverified.
    #[prost(bytes = "bytes", optional, tag = "1")]
    pub error: Option<Bytes>,
    #[prost(message, repeated, tag = "2")]
    pub children: Vec<Child>,
    #[prost(bytes = "bytes", tag = "4")]
    pub next_page_id: Bytes,
    #[prost(map = "string, message", tag = "5")]
    pub preloaded: HashMap<String, ContextResult>,
}

/// A linked sequence resumes with the original context state and the page ids already visited.
#[derive(Clone)]
pub struct Chain {
    query: Query,
    next: Bytes,
    seen: HashSet<Bytes>,
    pages: usize,
    reporting: Reporting,
}

/// Ordered context rows and whether Spotify reached the end of the sequence.
pub struct ResolvedSequence {
    pub tracks: Vec<ContextTrack>,
    pub complete: bool,
    /// The media ids of the spoken links among `tracks`, keyed by their occurrence id, which
    /// [`Session::speech_url`] turns into audio.
    pub speech: HashMap<String, Bytes>,
    /// Spotify's reporting decision id for each occurrence, when it gave one.
    pub decision_ids: HashMap<String, String>,
    /// The sequence provider Spotify named for this context.
    pub sequence_provider_id: Option<String>,
    known_prefix: usize,
}

impl ResolvedSequence {
    /// Flattens pages embedded in Connect messages and detects an unresolved continuation.
    pub fn from_context_pages(pages: Vec<ContextPage>) -> Self {
        let unresolved = |page: &ContextPage| {
            page.loading.unwrap_or_default()
                || (page.tracks.is_empty()
                    && page.page_url.as_deref().is_some_and(|url| !url.is_empty()))
        };
        let complete = pages.iter().all(|page| !unresolved(page))
            && pages
                .last()
                .is_none_or(|page| page.next_page_url.as_deref().is_none_or(str::is_empty));
        let mut known_prefix = 0;
        let mut next = None;
        for page in &pages {
            if next
                .zip(page.page_url.as_deref().filter(|url| !url.is_empty()))
                .is_some_and(|(expected, actual)| expected != actual)
            {
                break;
            }
            known_prefix += page.tracks.len();
            if unresolved(page) {
                break;
            }
            next = page.next_page_url.as_deref().filter(|url| !url.is_empty());
        }
        Self {
            complete,
            tracks: pages.into_iter().flat_map(|page| page.tracks).collect(),
            known_prefix,
            speech: HashMap::new(),
            decision_ids: HashMap::new(),
            sequence_provider_id: None,
        }
    }

    /// Returns the row only when every preceding position is accounted for.
    pub fn track_at(&self, index: usize) -> Option<&ContextTrack> {
        self.tracks.get(..self.known_prefix)?.get(index)
    }
}

impl Session {
    /// Resolves a playback context and follows its pages up to the safety limit.
    pub async fn resolve_sequence(&self, uri: &str, device_id: &str) -> Result<ResolvedSequence> {
        Ok(self.start_sequence(uri, device_id, MAX_PAGES).await?.0)
    }

    /// Reads at most `limit` linked pages, leaving ordinary and explicitly paged contexts intact.
    pub async fn start_sequence(
        &self,
        uri: &str,
        device_id: &str,
        limit: usize,
    ) -> Result<(ResolvedSequence, Option<Chain>)> {
        let request = ContextRequest {
            queries: vec![query(uri, None)],
            client: Some(sequence_client(device_id)),
        };
        let mut response: ContextResponse = http::read_rpc(self, RESOLVE_CONTEXT, &request).await?;
        let result = response
            .results
            .remove(&0)
            .context("missing Spotify context result")?;
        anyhow::ensure!(result.error.is_none(), "Spotify could not resolve context");
        let context = result.context.context("missing Spotify context")?;
        let reporting = context
            .timeline_behavior
            .and_then(|behavior| behavior.reporting)
            .unwrap_or_default();
        let query = query(uri, result.state);
        let mut speech: HashMap<_, _> = spoken(result.preloaded).collect();

        let (children, complete) = if let Some(sequence) = context.sequence {
            (sequence.children, true)
        } else if let Some(sequence) = context.paged_sequence {
            let complete = sequence.pages.len() <= MAX_PAGES;
            let page_ids = sequence
                .pages
                .iter()
                .take(MAX_PAGES)
                .filter(|page| page.children.is_empty() && !page.page_id.is_empty())
                .map(|page| page.page_id.clone())
                .collect();
            let mut resolved = resolve_pages(self, &query, device_id, page_ids).await?;
            let mut children = Vec::new();
            for page in sequence.pages.into_iter().take(MAX_PAGES) {
                if page.children.is_empty() && !page.page_id.is_empty() {
                    let result = resolved.next().context("missing Spotify page result")??;
                    speech.extend(spoken(result.preloaded));
                    children.extend(result.children);
                } else {
                    children.extend(page.children);
                }
            }
            (children, complete)
        } else if let Some(sequence) = context.chain_sequence {
            return read_chain(query, sequence, speech, reporting, limit, |context, id| {
                resolve_page(self, context, device_id, id)
            })
            .await;
        } else {
            anyhow::bail!("Spotify context has no sequence");
        };

        Ok((resolved(children, complete, speech, reporting), None))
    }

    /// Reads another batch without starting a new listening session.
    pub async fn continue_sequence(
        &self,
        device_id: &str,
        chain: Chain,
        limit: usize,
    ) -> Result<(ResolvedSequence, Option<Chain>)> {
        chain
            .read(limit, Vec::new(), HashMap::new(), |context, id| {
                resolve_page(self, context, device_id, id)
            })
            .await
    }
}

fn resolved(
    children: Vec<Child>,
    complete: bool,
    speech: HashMap<String, Bytes>,
    reporting: Reporting,
) -> ResolvedSequence {
    let known_prefix = children.len();
    let sequence_provider_id = match reporting.sequence_provider_id.is_empty() {
        false => Some(reporting.sequence_provider_id.clone()),
        true => children.iter().find_map(|child| {
            child
                .timeline_behavior
                .as_ref()
                .and_then(|behavior| behavior.reporting.as_ref())
                .map(|reporting| reporting.sequence_provider_id.as_str())
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        }),
    };
    let mut decision_ids = HashMap::new();
    let tracks = children
        .into_iter()
        .map(|child| {
            let child_reporting = child
                .timeline_behavior
                .and_then(|behavior| behavior.reporting)
                .unwrap_or_default();
            let decision = match child_reporting.decision_id.is_empty() {
                true => reporting.decision_id.clone(),
                false => child_reporting.decision_id,
            };
            if !decision.is_empty() && !child.uid.is_empty() {
                decision_ids.insert(child.uid.clone(), decision);
            }
            ContextTrack {
                uri: Some(child.context_id).filter(|uri| !uri.is_empty()),
                uid: Some(child.uid).filter(|uid| !uid.is_empty()),
                gid: None,
                metadata: child
                    .metadata
                    .map(|metadata| metadata.values)
                    .unwrap_or_default(),
            }
        })
        .collect();
    ResolvedSequence {
        tracks,
        complete,
        known_prefix,
        speech,
        decision_ids,
        sequence_provider_id,
    }
}

/// Follows the page IDs supplied by Spotify until the chain ends or the page limit is reached.
async fn read_chain<F: Future<Output = Result<PageResult>>>(
    query: Query,
    sequence: ChainSequence,
    mut speech: HashMap<String, Bytes>,
    reporting: Reporting,
    limit: usize,
    fetch: impl Fn(Query, Bytes) -> F,
) -> Result<(ResolvedSequence, Option<Chain>)> {
    let mut children = Vec::new();
    let mut next = sequence.next_page_id;
    let mut seen = HashSet::new();
    let mut pages = 0;
    if let Some(page) = sequence.page {
        if !page.page_id.is_empty() {
            seen.insert(page.page_id.clone());
        }
        children = page.children;
        if children.is_empty() && !page.page_id.is_empty() {
            let page = fetch(query.clone(), page.page_id).await?;
            speech.extend(spoken(page.preloaded));
            children = page.children;
            if !page.next_page_id.is_empty() {
                next = page.next_page_id;
            }
        }
        pages = 1;
    }

    Chain {
        query,
        next,
        seen,
        pages,
        reporting,
    }
    .read(limit.saturating_sub(pages), children, speech, fetch)
    .await
}

impl Chain {
    fn has_more(&self) -> bool {
        self.pages < MAX_PAGES && !self.next.is_empty()
    }

    /// Count visits across batches so a cycle cannot restart at a batch boundary.
    fn take_page(&mut self) -> Result<Bytes> {
        let id = std::mem::take(&mut self.next);
        anyhow::ensure!(
            self.seen.insert(id.clone()),
            "Spotify repeated a context page"
        );
        self.pages += 1;
        Ok(id)
    }

    async fn read<F: Future<Output = Result<PageResult>>>(
        mut self,
        limit: usize,
        mut children: Vec<Child>,
        mut speech: HashMap<String, Bytes>,
        fetch: impl Fn(Query, Bytes) -> F,
    ) -> Result<(ResolvedSequence, Option<Self>)> {
        for _ in 0..limit {
            if !self.has_more() {
                break;
            }
            let id = self.take_page()?;
            let page = fetch(self.query.clone(), id).await?;
            speech.extend(spoken(page.preloaded));
            children.extend(page.children);
            self.next = page.next_page_id;
        }
        let complete = self.next.is_empty();
        let resolved = resolved(children, complete, speech, self.reporting.clone());
        // The sequence provider keeps naming later pages' links, wherever this batch found it.
        if self.reporting.sequence_provider_id.is_empty()
            && let Some(id) = resolved.sequence_provider_id.as_ref()
        {
            self.reporting.sequence_provider_id = id.clone();
        }
        Ok((resolved, self.has_more().then_some(self)))
    }
}

async fn resolve_page(
    session: &Session,
    context: Query,
    device_id: &str,
    page_id: Bytes,
) -> Result<PageResult> {
    resolve_pages(session, &context, device_id, vec![page_id])
        .await?
        .next()
        .context("missing Spotify page result")?
}

/// Resolves already-known page IDs together and restores the order of the corresponding queries.
async fn resolve_pages(
    session: &Session,
    context: &Query,
    device_id: &str,
    page_ids: Vec<Bytes>,
) -> Result<impl Iterator<Item = Result<PageResult>>> {
    let count = page_ids.len();
    let request = PageRequest {
        queries: page_ids
            .into_iter()
            .map(|page_id| PageQuery {
                page_id,
                context_query: Some(context.clone()),
            })
            .collect(),
        client: Some(sequence_client(device_id)),
    };
    let mut response: PageResponse = if count == 0 {
        PageResponse::default()
    } else {
        http::read_rpc(session, RESOLVE_PAGE, &request).await?
    };
    Ok((0..count as u32).map(move |index| {
        let page = response
            .results
            .remove(&index)
            .context("missing Spotify page result")?;
        anyhow::ensure!(
            page.error.is_none(),
            "Spotify could not resolve context page"
        );
        Ok(page)
    }))
}

/// The media ids of the spoken links among `preloaded`, keyed by their occurrence id.
fn spoken(preloaded: HashMap<String, ContextResult>) -> impl Iterator<Item = (String, Bytes)> {
    preloaded.into_iter().filter_map(|(uid, result)| {
        let media = result
            .context?
            .timeline?
            .spans
            .into_iter()
            .find_map(|span| span.generated_audio)?
            .media_id;
        (!media.is_empty()).then_some((uid, media))
    })
}

fn query(uri: &str, state: Option<Bytes>) -> Query {
    Query {
        context_id: uri.to_owned(),
        state: state.map(|state| QueryState { state: Some(state) }),
    }
}

fn sequence_client(device_id: &str) -> Client {
    Client {
        device: Some(Device {
            device_id: device_id.to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn welcome_counts_towards_the_first_batch_and_later_pages_keep_the_session() {
        let start = ChainSequence {
            page: Some(Page {
                children: vec![Child {
                    context_id: "welcome".into(),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            next_page_id: Bytes::from_static(&[1]),
        };
        let state = Bytes::from_static(b"session");
        let fetch = |context: Query, id: Bytes| {
            assert_eq!(context.state.as_ref().unwrap().state.as_ref(), Some(&state));
            let n = id[0];
            std::future::ready(Ok(PageResult {
                children: vec![Child {
                    context_id: n.to_string(),
                    ..Default::default()
                }],
                next_page_id: Bytes::from(vec![if n == 4 { 1 } else { n + 1 }]),
                ..Default::default()
            }))
        };
        let (first, next) = read_chain(
            query("dj", Some(state.clone())),
            start,
            HashMap::new(),
            Reporting::default(),
            2,
            fetch,
        )
        .await
        .unwrap();
        assert_eq!(first.tracks.len(), 2);
        assert_eq!(first.track_at(1).unwrap().uri.as_deref(), Some("1"));
        let (more, next) = next
            .unwrap()
            .read(3, Vec::new(), HashMap::new(), fetch)
            .await
            .unwrap();
        assert_eq!(more.tracks.len(), 3);
        assert_eq!(more.track_at(2).unwrap().uri.as_deref(), Some("4"));
        // The last page points back to the first batch.
        assert!(
            next.unwrap()
                .read(3, Vec::new(), HashMap::new(), fetch)
                .await
                .is_err()
        );
    }
}
