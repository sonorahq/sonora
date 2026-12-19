//! Genius, the crowd-annotated lyrics catalogue. Genius sheets carry no timestamps, so every
//! hit is plain text: the search lists candidate songs and the song page carries the lyrics
//! inside the `data-lyrics-container` blocks of its markup.

use std::time::Duration;

use anyhow::{Context as _, Result};
use async_trait::async_trait;
use lyrics::lrc;
use music::{LyricsAttribution, LyricsHit, LyricsProvider, LyricsQuery};
use serde::Deserialize;
use tokio::task::JoinSet;

const SOURCE: &str = "Genius";
const SEARCH: &str = "https://genius.com/api/search/song";
const SITE: &str = "https://genius.com";
const CANDIDATES: usize = 3;
const PAGE_SIZE: &str = "8";
/// Genius can be slow under load, and the shared client sets no timeout.
const TIMEOUT: Duration = Duration::from_secs(15);
const AGENT: &str = concat!(
    "sonora/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/sonorahq/sonora)"
);

pub struct Genius {
    http: reqwest::Client,
}

impl Genius {
    /// Sends every request through `http`, which the app shares between its lyrics sources.
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    /// Fetches the song's page and reads its lyrics, unless the search already marked it
    /// instrumental, in which case no page is opened.
    async fn page(&self, song: &Song) -> Result<Option<LyricsHit>> {
        // only the site's own song paths are fetched, never an address the search hands back
        if !song.path.starts_with('/') || song.path.starts_with("//") {
            anyhow::bail!("genius offered a song path outside the site: {}", song.path);
        }
        if song.instrumental {
            return Ok(hit(song, None));
        }
        let url = format!("{SITE}{}", song.path);
        let response = self
            .http
            .get(&url)
            .header("User-Agent", AGENT)
            .header("Accept", "text/html")
            .timeout(TIMEOUT)
            .send()
            .await
            .context("cannot reach genius")?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("genius answered with status {status} for {}", song.path);
        }
        let html = response
            .text()
            .await
            .context("cannot read the genius song page")?;
        let Some(text) = page_lyrics(&html) else {
            return Ok(None);
        };
        Ok(hit(song, Some(&text)))
    }
}

#[derive(Deserialize)]
struct SearchAnswer {
    response: Option<SearchResult>,
}

#[derive(Deserialize)]
struct SearchResult {
    #[serde(default)]
    sections: Vec<Section>,
}

#[derive(Deserialize)]
struct Section {
    #[serde(default)]
    hits: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    #[serde(default, rename = "type")]
    kind: String,
    result: Option<Song>,
}

#[derive(Deserialize)]
struct Song {
    #[serde(default)]
    title: String,
    #[serde(default, rename = "primary_artist_names")]
    primary_artist_names: String,
    #[serde(default, rename = "artist_names")]
    artist_names: String,
    #[serde(default)]
    path: String,
    #[serde(default)]
    instrumental: bool,
}

impl Song {
    /// The artist Genius credits first, or every credited artist when it names no lead one.
    fn artist(&self) -> &str {
        match self.primary_artist_names.is_empty() {
            true => &self.artist_names,
            false => &self.primary_artist_names,
        }
    }

    /// Whether this is the queried track, judged as the lookup judges the hit built from it.
    /// Genius lists no length, so the length is never compared.
    fn is(&self, query: &LyricsQuery) -> bool {
        self.path.starts_with('/')
            && !self.path.starts_with("//")
            && lyrics::matches(query, &self.title, self.artist(), None)
    }
}

#[async_trait]
impl LyricsProvider for Genius {
    fn name(&self) -> &'static str {
        SOURCE
    }

    async fn search(&self, query: &LyricsQuery) -> Result<Vec<LyricsHit>> {
        let wanted = format!("{} {}", query.title, query.artist);
        let response = self
            .http
            .get(SEARCH)
            .query(&[("q", wanted.as_str()), ("per_page", PAGE_SIZE)])
            .header("User-Agent", AGENT)
            .header("Accept", "application/json")
            .timeout(TIMEOUT)
            .send()
            .await
            .context("cannot reach genius")?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("genius answered with status {status}");
        }
        let answer: SearchAnswer = response
            .json()
            .await
            .context("cannot read the genius search response")?;
        let songs = answer
            .response
            .map(|response| response.sections)
            .unwrap_or_default()
            .into_iter()
            .flat_map(|section| section.hits)
            .filter(|hit| hit.kind == "song")
            .filter_map(|hit| hit.result)
            .collect::<Vec<_>>();

        let mut pages: Vec<Song> = Vec::new();
        // a song the lookup would drop for not being the track is never opened
        for song in songs.into_iter().filter(|song| song.is(query)) {
            if pages.len() >= CANDIDATES || pages.iter().any(|page| page.path == song.path) {
                continue;
            }
            pages.push(song);
        }
        if pages.is_empty() {
            return Ok(Vec::new());
        }

        let mut tasks = JoinSet::new();
        for (index, song) in pages.into_iter().enumerate() {
            let genius = Self {
                http: self.http.clone(),
            };
            tasks.spawn(async move {
                let found = genius.page(&song).await.inspect_err(|error| {
                    log::warn!("lyrics: genius did not hand over {}: {error:#}", song.path);
                });
                (index, found)
            });
        }

        let mut found: Vec<(usize, Result<Option<LyricsHit>>)> = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            if let Ok(answer) = joined {
                found.push(answer);
            }
        }
        // answers arrive as their pages finish, so restore the order the search listed them in
        found.sort_by_key(|(index, _)| *index);

        let mut hits = Vec::new();
        let mut failure = None;
        for (_, answer) in found {
            match answer {
                Ok(Some(hit)) => hits.push(hit),
                Ok(None) => {}
                Err(error) => failure = failure.or(Some(error)),
            }
        }
        // a page that failed is not the same as a catalogue with nothing to offer: leaving the
        // error out here would have the lookup remember Genius as answered with no sheet
        if hits.is_empty()
            && let Some(error) = failure
        {
            return Err(error);
        }
        Ok(hits)
    }
}

/// Builds the hit for `song` from its page text. `None` text means the search already marked
/// the song instrumental and no page was opened.
fn hit(song: &Song, text: Option<&str>) -> Option<LyricsHit> {
    let labelled = text.is_some_and(lrc::only_instrumental);
    let quiet = song.instrumental || labelled;
    let lyrics = match quiet {
        true => lyrics::plain(""),
        false => lyrics::plain(text?),
    };
    if lyrics.is_empty() && !quiet {
        return None;
    }

    Some(LyricsHit {
        source: SOURCE,
        trust: 0,
        lyrics,
        instrumental: quiet,
        title: song.title.clone(),
        artist: song.artist().to_owned(),
        album: None,
        duration: None,
        writers: Vec::new(),
        attribution: Some(LyricsAttribution {
            page: format!("{SITE}{}", song.path),
            submitter: None,
        }),
    })
}

/// Extracts the lyrics from a Genius song page: every `data-lyrics-container` block's text,
/// with annotations and the page header left out, `<br>` turned into line breaks and HTML
/// entities decoded.
fn page_lyrics(html: &str) -> Option<String> {
    let blocks = containers(html);
    let text = blocks
        .iter()
        .map(|block| decode_entities(block).trim().to_owned())
        .filter(|block| !block.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// One `data-lyrics-container` element being read. `depth` counts open elements from the
/// container itself, and `skip` holds the depth of an excluded subtree whose text is dropped.
struct Open {
    depth: usize,
    skip: Option<usize>,
    text: String,
}

impl Open {
    fn text(&mut self, raw: &str) {
        if self.skip.is_none() {
            self.text.push_str(raw);
        }
    }

    fn newline(&mut self) {
        if self.skip.is_none() {
            self.text.push('\n');
        }
    }
}

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// The raw text of every `data-lyrics-container` element on the page, in page order.
fn containers(html: &str) -> Vec<String> {
    let bytes = html.as_bytes();
    let mut blocks = Vec::new();
    let mut open: Option<Open> = None;
    let mut i = 0;

    while i < bytes.len() {
        let Some(offset) = html[i..].find('<') else {
            if let Some(open) = &mut open {
                open.text(&html[i..]);
            }
            break;
        };
        let lt = i + offset;
        if lt > i
            && let Some(open) = &mut open
        {
            open.text(&html[i..lt]);
        }

        // comments and doctypes are markup, not text
        if html[lt..].starts_with("<!--") {
            i = html[lt + 4..]
                .find("-->")
                .map_or(bytes.len(), |end| lt + 4 + end + 3);
            continue;
        }
        if html[lt..].starts_with("<!") || html[lt..].starts_with("<?") {
            i = html[lt..].find('>').map_or(bytes.len(), |end| lt + end + 1);
            continue;
        }

        // a tag ends at the first `>` outside a quoted attribute value
        let mut j = lt + 1;
        let mut quote: Option<u8> = None;
        while j < bytes.len() {
            let byte = bytes[j];
            match quote {
                Some(q) if byte == q => quote = None,
                Some(_) => {}
                None if byte == b'"' || byte == b'\'' => quote = Some(byte),
                None if byte == b'>' => break,
                None => {}
            }
            j += 1;
        }
        if j >= bytes.len() {
            break;
        }
        let raw = &html[lt + 1..j];
        i = j + 1;
        let closing = raw.starts_with('/');
        let body = raw[if closing { 1 } else { 0 }..].trim_start();
        let name_end = body
            .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
            .unwrap_or(body.len());
        let name = body[..name_end].to_ascii_lowercase();
        let attrs = &body[name_end..];
        let self_closing = raw.trim_end().ends_with('/') || VOID.contains(&name.as_str());

        // raw-text elements are not markup: a template or script string mentioning a lyrics
        // container must not be mistaken for one, whether or not a container is open
        if !closing && (name == "script" || name == "style") {
            i = raw_text_end(html, i, &name);
            continue;
        }

        match &mut open {
            None => {
                if !closing
                    && !self_closing
                    && name == "div"
                    && attr(attrs, "data-lyrics-container")
                        .is_some_and(|value| value.is_empty() || value == "true")
                {
                    open = Some(Open {
                        depth: 1,
                        skip: None,
                        text: String::new(),
                    });
                }
            }
            Some(container) => {
                if closing {
                    // raw-text elements are skipped whole above, so any closing tag seen here
                    // is stray and must not change the container's nesting
                    if VOID.contains(&name.as_str()) || name == "script" || name == "style" {
                        continue;
                    }
                    if container.skip == Some(container.depth) {
                        container.skip = None;
                    }
                    container.depth -= 1;
                    if container.depth == 0
                        && let Some(done) = open.take()
                    {
                        blocks.push(done.text);
                    }
                } else if name == "br" {
                    container.newline();
                } else if !self_closing {
                    container.depth += 1;
                    let excluded = attr(attrs, "data-exclude-from-selection").is_some();
                    if excluded && container.skip.is_none() {
                        container.skip = Some(container.depth);
                    }
                }
            }
        }
    }
    blocks
}

/// The offset just past the closing tag of the raw-text element `name` whose content starts at
/// `from`, or the end of `html` when the element is never closed. Raw-text elements have no
/// nested markup, so their content is skipped up to the first matching closing tag.
fn raw_text_end(html: &str, from: usize, name: &str) -> usize {
    let mut i = from;
    while let Some(offset) = html[i..].find('<') {
        let lt = i + offset;
        let mut at = lt + 1;
        if !html[at..].starts_with('/') {
            i = lt + 1;
            continue;
        }
        at += 1;
        let rest = &html[at..];
        let ends_here = rest.len() >= name.len()
            && rest.is_char_boundary(name.len())
            && rest[..name.len()].eq_ignore_ascii_case(name)
            && rest[name.len()..]
                .chars()
                .next()
                .is_some_and(|next| next == '>' || next == '/' || next.is_whitespace());
        if ends_here {
            return html[lt..].find('>').map_or(html.len(), |end| lt + end + 1);
        }
        i = lt + 1;
    }
    html.len()
}

/// How far past an `&` a character reference may reach. Named references are short and a numeric
/// reference is a handful of digits however many leading zeroes it pads itself with.
const REFERENCE_REACH: usize = 32;

/// Decodes the HTML entities a lyrics page uses: the usual named ones and every numeric
/// reference, leading zeroes included. Unknown references are left as written.
fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        // bound the look for `;` so a stray `&` never scans the rest of a long sheet
        let end = after
            .as_bytes()
            .iter()
            .take(REFERENCE_REACH)
            .position(|byte| *byte == b';');
        let Some(end) = end else {
            out.push('&');
            rest = after;
            continue;
        };
        match decode_reference(&after[..end]) {
            Some(letter) => {
                out.push(letter);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The character a single reference body names: one of the named entities a lyrics page uses,
/// or a decimal or hexadecimal numeric reference.
fn decode_reference(entity: &str) -> Option<char> {
    if let Some(number) = entity.strip_prefix('#') {
        let code = match number.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => number.parse::<u32>().ok(),
        }?;
        return char::from_u32(code);
    }
    Some(match entity {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ndash" => '\u{2013}',
        "mdash" => '\u{2014}',
        "hellip" => '\u{2026}',
        "lsquo" => '\u{2018}',
        "rsquo" => '\u{2019}',
        "ldquo" => '\u{201c}',
        "rdquo" => '\u{201d}',
        _ => return None,
    })
}

/// The value of attribute `wanted` in a tag's attribute text, or `None` when the attribute is
/// absent. A valueless attribute yields an empty value.
fn attr<'a>(attrs: &'a str, wanted: &str) -> Option<&'a str> {
    let mut rest = attrs;
    loop {
        let start = rest.find(|c: char| !c.is_whitespace())?;
        rest = &rest[start..];
        if let Some(stripped) = rest.strip_prefix('/') {
            rest = stripped;
            continue;
        }
        let name_end = rest
            .find(|c: char| c.is_whitespace() || c == '=' || c == '/')
            .unwrap_or(rest.len());
        let name = &rest[..name_end];
        rest = rest[name_end..].trim_start();
        let value = if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            if let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') {
                let after = &after[1..];
                let end = after.find(quote).unwrap_or(after.len());
                rest = &after[end..];
                if end < after.len() {
                    rest = &rest[quote.len_utf8()..];
                }
                &after[..end]
            } else {
                let end = after
                    .find(|c: char| c.is_whitespace())
                    .unwrap_or(after.len());
                rest = &after[end..];
                &after[..end]
            }
        } else {
            ""
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(value);
        }
        if name.is_empty() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><body>
        <div data-lyrics-container="true" class="Lyrics__Container">
            <div data-exclude-from-selection="true" class="LyricsHeader"><div><span>12 Contributors</span></div><div>Title Lyrics</div></div>
            [Verse 1]<br/>Is this the real life?<br/><a href="/annotation"><span>Is this just fantasy?</span></a><br/><br/>[Chorus]<br/>Don&#x27;t stop me now &amp; I&rsquo;m having a good time
        </div>
        <div data-lyrics-container="true" class="Lyrics__Container"><div data-exclude-from-selection="true"></div></div>
        <div data-lyrics-container="true" class="Lyrics__Container">[Outro]<br/>Any way the wind blows</div>
        <aside>You might also like</aside>
    </body></html>"#;

    fn song(path: &str) -> Song {
        Song {
            title: "Bohemian Rhapsody".into(),
            primary_artist_names: "Queen".into(),
            artist_names: "Queen".into(),
            path: path.into(),
            instrumental: false,
        }
    }

    fn query(title: &str, artist: &str) -> LyricsQuery {
        LyricsQuery {
            title: title.into(),
            artist: artist.into(),
            album: None,
            duration: Duration::ZERO,
            track: None,
        }
    }

    #[test]
    fn reads_every_container_without_the_header_or_the_sidebar() {
        let lyrics = page_lyrics(PAGE).expect("the page has lyrics");
        assert_eq!(
            lyrics,
            "[Verse 1]\nIs this the real life?\nIs this just fantasy?\n\n[Chorus]\nDon't stop me now & I\u{2019}m having a good time\n\n[Outro]\nAny way the wind blows"
        );
    }

    #[test]
    fn a_script_mentioning_a_container_is_not_read_as_lyrics() {
        let html = r#"<html><head><script>window.template = '<div data-lyrics-container="true">placeholder</div>';</script><style>/* <div data-lyrics-container="true">styles</div> */</style></head><body><div data-lyrics-container="true">Real<br/>lyrics</div></body></html>"#;
        assert_eq!(
            page_lyrics(html).expect("the page has lyrics"),
            "Real\nlyrics"
        );
    }

    #[test]
    fn raw_text_runs_to_its_real_closing_tag() {
        // an opening tag or a longer name inside the script does not close it
        let html = r#"<script>const t='<script></scripture><div data-lyrics-container="true">placeholder</div>';</script><div data-lyrics-container="true">Real</div>"#;
        assert_eq!(page_lyrics(html).expect("the page has lyrics"), "Real");
    }

    #[test]
    fn a_script_inside_a_container_is_skipped_without_unbalancing_it() {
        let html = r#"<div data-lyrics-container="true">Before<script>if (a<b) { const x = '</div>'; }</script>After</div><div data-lyrics-container="true">Real</div>"#;
        assert_eq!(
            page_lyrics(html).expect("the page has lyrics"),
            "BeforeAfter\n\nReal"
        );
    }

    #[test]
    fn a_stray_script_end_tag_does_not_close_a_container() {
        let html = r#"<div data-lyrics-container="true">Before</script>After</div>"#;
        assert_eq!(
            page_lyrics(html).expect("the page has lyrics"),
            "BeforeAfter"
        );
    }

    #[test]
    fn a_page_without_containers_has_no_lyrics() {
        assert!(page_lyrics("<html><body><p>instrumental</p></body></html>").is_none());
    }

    #[test]
    fn numeric_entities_decode_even_with_leading_zeroes_and_unknown_ones_stay() {
        assert_eq!(
            decode_entities("caf&#233; &#0000000000065; &#x1F600; &bogus; &amp"),
            "café A 😀 &bogus; &amp"
        );
    }

    #[test]
    fn only_genius_song_paths_are_followed() {
        assert!(song("/Queen-bohemian-rhapsody-lyrics").is(&query("Bohemian Rhapsody", "Queen")));
        assert!(
            !song("/Queen-bohemian-rhapsody-lyrics").is(&query("Bohemian Rhapsody", "The Muppets"))
        );
        assert!(!song("https://evil.example/x").is(&query("Bohemian Rhapsody", "Queen")));
        assert!(!song("//evil.example/x").is(&query("Bohemian Rhapsody", "Queen")));
    }

    #[test]
    fn a_hit_links_its_genius_page_and_reads_plain_text() {
        let hit = hit(
            &song("/Queen-bohemian-rhapsody-lyrics"),
            Some("Is this the real life?"),
        )
        .expect("the sheet has lyrics");
        assert!(!hit.lyrics.synced());
        assert!(!hit.instrumental);
        assert_eq!(
            hit.attribution.unwrap().page,
            "https://genius.com/Queen-bohemian-rhapsody-lyrics"
        );
    }

    #[test]
    fn an_instrumental_song_needs_no_page_and_a_blank_sheet_is_dropped() {
        let mut quiet = song("/x-lyrics");
        quiet.instrumental = true;
        assert!(hit(&quiet, None).expect("instrumental").instrumental);
        assert!(hit(&song("/x-lyrics"), None).is_none());
        assert!(hit(&song("/x-lyrics"), Some("   ")).is_none());
        assert!(
            hit(&song("/x-lyrics"), Some("[Instrumental]"))
                .expect("labelled")
                .instrumental
        );
    }
}
