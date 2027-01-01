use std::time::Duration;

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

use music::{Lyrics, WritingSystem};

/// A service that can translate lyrics into the language chosen in Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provider {
    /// The free Google Translate endpoint, which needs no key.
    #[default]
    Google,
    /// Google's Gemini API, which needs a key saved in Settings.
    Gemini,
    /// OpenAI's own chat completions endpoint, which needs a key saved in Settings.
    OpenAI,
    /// Any endpoint that speaks the OpenAI chat completions shape, with the base URL and
    /// model name saved in Settings.
    OpenAiCompatible,
}

impl Provider {
    /// The name shown in Settings and in error messages.
    pub fn name(self) -> &'static str {
        match self {
            Self::Google => "Google Translate",
            Self::Gemini => "Gemini",
            Self::OpenAI => "OpenAI",
            Self::OpenAiCompatible => "OpenAI-compatible",
        }
    }

    /// Whether the provider needs an API key saved in Settings before it can translate.
    pub fn needs_key(self) -> bool {
        !matches!(self, Self::Google)
    }

    /// The OS keychain entry the provider's key is stored under, in the shape the
    /// vault's master key uses. Google needs no key.
    pub fn keychain_url(self) -> Option<&'static str> {
        match self {
            Self::Google => None,
            Self::Gemini => Some("sonora://gemini"),
            Self::OpenAI => Some("sonora://openai"),
            Self::OpenAiCompatible => Some("sonora://openai-compatible"),
        }
    }

    /// The short name that tells providers apart in a translation cache key.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Google => "google",
            Self::Gemini => "gemini",
            Self::OpenAI => "openai",
            Self::OpenAiCompatible => "openai-compatible",
        }
    }
}

/// What a translation run needs: which provider to ask, the base URL and model name
/// from Settings, and the language to translate into, as a BCP 47 tag such as `fa`
/// or `zh-CN`. Only [`Provider::OpenAiCompatible`] reads the base URL and model:
/// Gemini and OpenAI always use their own endpoint and model, so a stale custom
/// server can hijack neither. An empty target means English.
#[derive(Clone, Debug, Default)]
pub struct TranslateRequest {
    pub provider: Provider,
    pub base_url: String,
    pub model: String,
    pub target: String,
    /// The provider's API key, read from the OS keychain by the caller. It is never
    /// saved in settings, never logged, and never part of a cache key.
    pub api_key: Option<String>,
}

impl TranslateRequest {
    /// What tells one provider setup from another in a translation cache key: the
    /// provider, and for the custom server its address and model, so switching
    /// provider, server, or model translates again instead of re-attaching the old
    /// setup's words. The API key is never part of it.
    pub fn cache_identity(&self) -> String {
        match self.provider {
            // The address and model are length-prefixed: joined with a plain
            // separator, one setup's address could run into the other's model
            // (`/v1` + `foo:bar` against `/v1:foo` + `bar`) and the two would
            // share one cache identity.
            Provider::OpenAiCompatible => {
                let base = normalized_base(&self.base_url);
                let model = self.model.trim();
                format!(
                    "{}:{}:{}:{}:{}",
                    self.provider.slug(),
                    base.len(),
                    base,
                    model.len(),
                    model
                )
            }
            provider => provider.slug().to_owned(),
        }
    }

    /// Whether a usable key came with the request. Always true for Google.
    pub fn has_key(&self) -> bool {
        !self.provider.needs_key()
            || self
                .api_key
                .as_deref()
                .is_some_and(|key| !key.trim().is_empty())
    }

    /// The language translations target, as a BCP 47 tag. Empty means English.
    pub fn target_tag(&self) -> &str {
        match self.target.trim() {
            "" => "en",
            tag => tag,
        }
    }
}

/// The translation of one sheet, one entry per line of the sheet it was made
/// from: a synced sheet's lines, or the lines of a plain sheet's text. It
/// stands beside the sheet rather than in it, since the sheet itself is
/// sonora-core's and carries no translation. An entry is `None` where the
/// line needed no translation; a translation of nothing but `None`s is the
/// kept answer for a sheet already in the target language, so it is not
/// sent again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Translation {
    lines: Vec<Option<String>>,
}

impl Translation {
    /// A translation from its lines, in the order of the sheet's own.
    pub fn new(lines: Vec<Option<String>>) -> Self {
        Self { lines }
    }

    /// The translated text of the sheet's line `index`, when it has one.
    pub fn line(&self, index: usize) -> Option<&str> {
        self.lines.get(index).and_then(Option::as_deref)
    }

    /// Every line, in order.
    pub fn lines(&self) -> &[Option<String>] {
        &self.lines
    }

    /// Whether any line carries a translation.
    pub fn any(&self) -> bool {
        self.lines.iter().any(Option::is_some)
    }

    /// The translation as one text, a line for each line of a plain sheet,
    /// blank where that line needed none.
    pub fn plain_text(&self) -> String {
        self.lines
            .iter()
            .map(|line| line.as_deref().unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// A custom server's address as its cache identity reads it: trimmed, no
/// trailing slash, and the scheme and host lowercased, since neither is
/// case-sensitive -- `https://Relay.Example/v1` is the same server as
/// `https://relay.example/v1` and must not spend a second request for a
/// translation already kept. The path keeps its case: a server may tell
/// `/V1` from `/v1`. Anything that does not parse as scheme and authority
/// is left as typed, apart from the trim.
fn normalized_base(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    let Some((scheme, rest)) = base.split_once("://") else {
        return base.to_owned();
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, ""),
    };
    // Userinfo, when present, is not the host; the host follows the last @.
    let (userinfo, host_port) = match authority.rsplit_once('@') {
        Some((userinfo, host_port)) => (Some(userinfo), host_port),
        None => (None, authority),
    };
    let host = match host_port.strip_prefix('[') {
        // An IPv6 literal: the host runs to the closing bracket.
        Some(rest) => match rest.split_once(']') {
            Some((host, port)) => format!("[{}]{port}", host.to_lowercase()),
            None => host_port.to_lowercase(),
        },
        None => match host_port.split_once(':') {
            Some((host, port)) => format!("{}:{port}", host.to_lowercase()),
            None => host_port.to_lowercase(),
        },
    };
    let authority = match userinfo {
        Some(userinfo) => format!("{userinfo}@{host}"),
        None => host,
    };
    format!("{}://{authority}{path}", scheme.to_lowercase())
}

/// Why a translation run failed, classified so it is safe to log and to act on: a kind
/// never carries a URL, a key, or lyrics text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// The request never reached the provider: DNS or TCP connect failed.
    Connect,
    /// The request timed out.
    Timeout,
    /// The provider answered with an HTTP error status.
    Status(u16),
    /// The response body could not be read.
    Decode,
    /// The provider needs a key and none is saved.
    NoKey,
    /// The OpenAI-compatible provider needs a base URL in Settings.
    NoBaseUrl,
    /// The OpenAI-compatible base URL is not HTTPS (or local HTTP), so the key
    /// would cross the network in the clear.
    InsecureBaseUrl,
    /// The OpenAI-compatible provider needs a model name in Settings.
    NoModel,
    /// The AI provider answered in a shape the code does not understand.
    UnexpectedShape,
    /// The Google endpoint answered, but no chunk could be read back.
    GoogleUnparseable,
    /// The AI provider refused to translate the lyrics, or ran out of output room.
    Blocked,
    /// The translation task was cancelled or panicked.
    Cancelled,
    /// The failure could not be classified.
    Unknown,
}

impl FailureKind {
    /// The one token written to the log for this kind.
    pub fn token(self) -> String {
        match self {
            Self::Connect => "connect".to_owned(),
            Self::Timeout => "timeout".to_owned(),
            Self::Status(status) => format!("http-{status}"),
            Self::Decode => "decode".to_owned(),
            Self::NoKey => "no-key".to_owned(),
            Self::NoBaseUrl => "no-base-url".to_owned(),
            Self::InsecureBaseUrl => "insecure-base-url".to_owned(),
            Self::NoModel => "no-model".to_owned(),
            Self::UnexpectedShape => "unexpected-shape".to_owned(),
            Self::GoogleUnparseable => "google-unparseable".to_owned(),
            Self::Blocked => "blocked".to_owned(),
            Self::Cancelled => "cancelled".to_owned(),
            Self::Unknown => "unknown".to_owned(),
        }
    }

    /// Whether the failure is about the key: no key saved, or the provider rejected
    /// the request as unauthorized. Only these deserve the "check the key" message.
    pub fn is_key_error(self) -> bool {
        matches!(self, Self::NoKey | Self::Status(401) | Self::Status(403))
    }

    /// Whether the run is worth trying once more: only failures where the request
    /// never completed. A rejected request or an unreadable answer would fail again.
    pub fn is_retryable(self) -> bool {
        matches!(self, Self::Connect | Self::Timeout)
    }

    /// Whether the provider rate-limited the run: only a 429. A rate-limited run
    /// waits and tries once more, later.
    pub fn is_rate_limited(self) -> bool {
        matches!(self, Self::Status(429))
    }

    /// Classifies an error by what it carries: a kind attached by the translation
    /// code itself, a cancelled task, or a request error, whose flags and status code
    /// alone are read. The error's message is never read: it can name the request
    /// URL, which can carry the key. `None` means the error carries none of these,
    /// and the request itself must say why it failed.
    fn from_error(error: &anyhow::Error) -> Option<Self> {
        if let Some(kinded) = error
            .chain()
            .find_map(|cause| cause.downcast_ref::<KindedError>())
        {
            return Some(kinded.0);
        }
        if error
            .chain()
            .any(|cause| cause.downcast_ref::<tokio::task::JoinError>().is_some())
        {
            return Some(Self::Cancelled);
        }
        let request = error
            .chain()
            .find_map(|cause| cause.downcast_ref::<reqwest::Error>())?;
        Some(if let Some(status) = request.status() {
            Self::Status(status.as_u16())
        } else if request.is_timeout() {
            Self::Timeout
        } else if request.is_connect() {
            Self::Connect
        } else if request.is_decode() {
            Self::Decode
        } else {
            Self::Unknown
        })
    }
}

/// An error that carries only a [`FailureKind`], so the reason a run failed survives
/// to the caller without ever naming a URL, a key, or lyrics text. A rate limit may
/// also carry the wait the provider asked for.
#[derive(Debug)]
pub struct KindedError(FailureKind, Option<Duration>);

impl std::fmt::Display for KindedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "translation failed: {}", self.0.token())
    }
}

impl std::error::Error for KindedError {}

/// Classifies why a translation run failed, for the log line, the message shown, and
/// whether to try again. The error itself is asked first; when it carries no request
/// at all, the request says why, because a missing key, base URL, or model fails
/// before any HTTP, and anything else that far along is an answer the code could
/// not read.
pub fn classify_error(error: &anyhow::Error, request: &TranslateRequest) -> FailureKind {
    if let Some(kind) = FailureKind::from_error(error) {
        return kind;
    }
    if request.provider == Provider::OpenAiCompatible {
        if request.base_url.trim().is_empty() {
            return FailureKind::NoBaseUrl;
        }
        if !secure_base_url(request.base_url.trim()) {
            return FailureKind::InsecureBaseUrl;
        }
        if request.model.trim().is_empty() {
            return FailureKind::NoModel;
        }
    }
    if !request.has_key() {
        return FailureKind::NoKey;
    }
    match request.provider {
        Provider::Google => FailureKind::GoogleUnparseable,
        _ => FailureKind::UnexpectedShape,
    }
}

/// The wait a rate-limited run was asked for, when the error carries one. Like the
/// classifier, only the kind attached by the translation code itself is read, never
/// an error message, which can name the request URL.
pub fn failure_delay(error: &anyhow::Error) -> Option<Duration> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<KindedError>())
        .and_then(|kinded| kinded.1)
}

/// A client for one translation run: fresh, so no pooled connection from an earlier
/// run is reused, with bounded waits, so a failure surfaces in seconds instead of
/// hanging on the operating system's own timeouts.
pub fn translation_client() -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        // No redirects at all: a redirect could carry the provider key and
        // the lyrics to another host, or downgrade the request to cleartext.
        // Every endpoint here answers directly, so a redirect is an error.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .pool_max_idle_per_host(0)
        .build()
        .context("could not build the secure translation client")
}

/// The most a provider's answer may weigh. A song's translation is a few
/// kilobytes; anything near this is a broken or hostile server, and reading
/// it whole would let it spend the app's memory.
const MAX_ANSWER_BYTES: usize = 2 * 1024 * 1024;

/// Reads a response body up to [`MAX_ANSWER_BYTES`], answering an error past
/// that instead of holding however much a server chooses to send.
async fn bounded_body(mut response: reqwest::Response) -> anyhow::Result<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_ANSWER_BYTES as u64)
    {
        anyhow::bail!("provider answer is too large");
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > MAX_ANSWER_BYTES {
            anyhow::bail!("provider answer is too large");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The writing system a language tag is written in, when it has one of its own.
/// Latin-script languages have none here: Latin letters cannot tell English from
/// French, so no script check can say lyrics are already in the target language.
fn script_for_tag(tag: &str) -> Option<WritingSystem> {
    match tag.split(['-', '_']).next().unwrap_or_default() {
        "ja" => Some(WritingSystem::Japanese),
        "zh" => Some(WritingSystem::Chinese),
        "ko" => Some(WritingSystem::Korean),
        // Cyrillic and Arabic scripts are shared by several languages, so the
        // script alone cannot say the lyrics are already in the target
        // language: Russian lyrics asked for in Ukrainian must still be
        // sent. Persian and Arabic share a script too, but their letters
        // and common words tell them apart; see `arabic_script_language`.
        "el" => Some(WritingSystem::Greek),
        _ => None,
    }
}

/// The name an AI provider is asked to translate into, in English, for a language
/// tag. Unknown tags are named by the tag itself.
fn language_name(tag: &str) -> &str {
    match tag {
        "en-US" | "en" => "English",
        "de" => "German",
        "es" => "Spanish",
        "fr" => "French",
        "it" => "Italian",
        "id" => "Indonesian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "pl" => "Polish",
        "cs" => "Czech",
        "pt-BR" => "Portuguese (Brazil)",
        "pt-PT" => "Portuguese (Portugal)",
        "zh-CN" | "zh-Hans" => "Chinese (Simplified)",
        "zh-TW" | "zh-Hant" => "Chinese (Traditional)",
        "zh" => "Chinese",
        "tr" => "Turkish",
        "sq" => "Albanian",
        "vi" => "Vietnamese",
        "fa" => "Persian",
        "ar" => "Arabic",
        _ => tag,
    }
}

/// The code the free Google endpoint wants for a language tag. Region variants of
/// Chinese keep their region; every other tag is trimmed to its language part.
fn google_code(tag: &str) -> &str {
    // The endpoint names the Chinese variants by region, not by script.
    match chinese_variant(tag) {
        Some(ChineseVariant::Simplified) => return "zh-CN",
        Some(ChineseVariant::Traditional) => return "zh-TW",
        None => {}
    }
    if tag.starts_with("zh-") {
        return tag;
    }
    tag.split(['-', '_']).next().unwrap_or(tag)
}

/// Which Chinese a tag asks for, by script subtag (`zh-Hans`, `zh-Hant`)
/// or by region (`zh-CN`, `zh-TW`). The script subtag wins when both appear.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ChineseVariant {
    Simplified,
    Traditional,
}

fn chinese_variant(tag: &str) -> Option<ChineseVariant> {
    let subtags: Vec<String> = tag
        .split(['-', '_'])
        .map(|part| part.to_ascii_lowercase())
        .collect();
    if subtags.first().map(String::as_str) != Some("zh") {
        return None;
    }
    if subtags.iter().any(|part| part == "hans") {
        return Some(ChineseVariant::Simplified);
    }
    if subtags.iter().any(|part| part == "hant") {
        return Some(ChineseVariant::Traditional);
    }
    match subtags.get(1).map(String::as_str) {
        Some("cn" | "sg") => Some(ChineseVariant::Simplified),
        Some("tw" | "hk" | "mo") => Some(ChineseVariant::Traditional),
        _ => None,
    }
}

/// Whether the target language's own script makes up most of every letter in
/// `texts`, Latin letters included. A mostly-English song with a Greek chorus
/// is not already Greek, and one Japanese word does not make a song Japanese,
/// so the target script must hold a strict majority of all letters before a
/// sheet is left unsent. Japanese counts kana and kanji together. Simplified
/// and Traditional Chinese share the Han script, so characters that exist in
/// only one of them break the tie when they appear; with none, Han alone
/// cannot tell the two apart and the sheet counts as already Chinese.
fn target_script_dominates(texts: &[String], target: &str) -> bool {
    let Some(wanted) = script_for_tag(target) else {
        return false;
    };
    let (mut total, mut matching, mut kana) = (0usize, 0usize, 0usize);
    let (mut simplified, mut traditional) = (0usize, 0usize);
    for letter in texts.iter().flat_map(|text| text.chars()) {
        if !letter.is_alphabetic() {
            continue;
        }
        total += 1;
        if is_kana(letter) {
            kana += 1;
        }
        let system = if is_kana(letter) {
            WritingSystem::Japanese
        } else if latin(letter) {
            WritingSystem::Other
        } else {
            system_of(letter)
        };
        // Kanji in a Japanese sheet is Japanese, not Chinese.
        let matches = system == wanted
            || (wanted == WritingSystem::Japanese && system == WritingSystem::Chinese);
        if matches {
            matching += 1;
        }
        if SIMPLIFIED_ONLY.contains(letter) {
            simplified += 1;
        }
        if TRADITIONAL_ONLY.contains(letter) {
            traditional += 1;
        }
    }
    if total == 0 || matching * 2 <= total {
        return false;
    }
    // Han characters alone are Chinese, not Japanese: a Japanese sheet
    // carries kana through it, so a sheet with none, or a stray kana in a
    // Chinese sheet, is still sent for a Japanese target.
    if wanted == WritingSystem::Japanese && kana * 8 < total {
        return false;
    }
    match chinese_variant(target) {
        Some(ChineseVariant::Simplified) => traditional <= simplified,
        Some(ChineseVariant::Traditional) => simplified <= traditional,
        None => true,
    }
}

/// Which of Persian and Arabic an Arabic-script sheet is written in, when
/// its letters and common words settle it. The two share a script, so the
/// script alone cannot: Arabic lyrics asked for in Persian must be sent,
/// while Persian lyrics asked for in Persian must not be sent and come
/// back as formal Persian. Persian-only letters (پ چ گ ژ, and the Persian
/// forms ک ی), the zero-width non-joiner Persian words are joined with,
/// and common Persian words count for Persian; Arabic-only letters (ة,
/// and the Arabic forms ك ي), words carrying the definite article ال, and
/// common Arabic words count for Arabic. The sheet counts as one of them
/// only when Arabic-script letters make up most of every letter and that
/// side's evidence beats the other's; with no evidence either way the
/// sheet is sent, as before. Urdu and Pashto write in the same script
/// with letters of their own, so a sheet carrying those is neither.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ArabicScriptLanguage {
    Persian,
    Arabic,
}

fn arabic_script_language(texts: &[String]) -> Option<ArabicScriptLanguage> {
    let (mut total, mut arabic_script) = (0usize, 0usize);
    let (mut persian, mut arabic) = (0usize, 0usize);
    for text in texts {
        for letter in text.chars() {
            if letter == '\u{200c}' {
                persian += 2;
                continue;
            }
            if !letter.is_alphabetic() {
                continue;
            }
            total += 1;
            if system_of(letter) == WritingSystem::Arabic {
                arabic_script += 1;
            }
            match letter {
                // Persian-only letters, and the Persian forms of kaf/yeh.
                'پ' | 'چ' | 'گ' | 'ژ' | 'ک' | 'ی' => persian += 2,
                // Arabic-only teh marbuta, and the Arabic forms of kaf/yeh.
                'ة' | 'ك' | 'ي' => arabic += 2,
                // Letters of Urdu and Pashto, which are neither language.
                'ے' | 'ھ' | 'ٹ' | 'ڈ' | 'ڑ' | 'ښ' | 'ګ' | 'ڼ' | 'ړ' => return None,
                _ => {}
            }
        }
        for word in text.split(|letter: char| !letter.is_alphabetic()) {
            if word.is_empty() {
                continue;
            }
            if PERSIAN_WORDS.contains(&word) {
                persian += 2;
            } else if ARABIC_WORDS.contains(&word) {
                arabic += 2;
            } else if word.starts_with("ال") && word.chars().count() > 3 {
                // The definite article, which Persian does not carry.
                arabic += 1;
            }
        }
    }
    if total == 0 || arabic_script * 2 <= total {
        return None;
    }
    if persian > arabic && persian >= 2 {
        Some(ArabicScriptLanguage::Persian)
    } else if arabic > persian && arabic >= 2 {
        Some(ArabicScriptLanguage::Arabic)
    } else {
        None
    }
}

/// Common Persian words, formal and colloquial, that Arabic does not use
/// this way. Words both languages share, such as من, are left out.
const PERSIAN_WORDS: &[&str] = &[
    "تو",
    "اون",
    "این",
    "آن",
    "که",
    "را",
    "رو",
    "به",
    "از",
    "در",
    "با",
    "برای",
    "نیست",
    "هست",
    "است",
    "بود",
    "شد",
    "میشه",
    "نمیشه",
    "می‌شود",
    "نمی‌شود",
    "دارم",
    "داری",
    "داره",
    "داریم",
    "دارن",
    "میخوام",
    "میخوای",
    "میخواد",
    "می‌خواهم",
    "نمیتونم",
    "چیه",
    "کجا",
    "چرا",
    "چطور",
    "دیگه",
    "فقط",
    "هنوز",
    "همیشه",
    "هرگز",
    "شاید",
    "باید",
    "اگر",
    "اگه",
    "ولی",
    "چون",
    "پیش",
    "خوابم",
    "دلم",
    "چشمام",
    "میکنم",
    "می‌کنم",
    "میکنی",
    "میکنه",
    "کردم",
    "کردی",
    "گفتم",
    "گفتی",
    "رفتم",
    "رفتی",
    "اومدم",
    "بیا",
    "بمون",
    "نرو",
    "خداحافظ",
];

/// Common Arabic words that Persian does not use this way.
const ARABIC_WORDS: &[&str] = &[
    "أنا",
    "أنت",
    "أنتِ",
    "هو",
    "هي",
    "نحن",
    "في",
    "إلى",
    "على",
    "لا",
    "لم",
    "لن",
    "كان",
    "يكون",
    "هذا",
    "هذه",
    "ذلك",
    "التي",
    "الذي",
    "مع",
    "عن",
    "بعد",
    "قبل",
    "عند",
    "بين",
    "كيف",
    "متى",
    "أين",
    "لماذا",
    "يا",
    "حبيبي",
    "قلبي",
    "مرحبا",
    "أحبك",
    "ليلة",
    "الليل",
    "الحب",
    "سلام",
    "السلام",
    "شكرا",
    "نعم",
    "ماذا",
    "هناك",
    "هنا",
    "أيضا",
    "جدا",
    "أبدا",
];

/// Whether the sheet is already in the target language when that language
/// is Persian or Arabic, told apart by `arabic_script_language`.
fn already_persian_or_arabic(texts: &[String], target: &str) -> bool {
    let wanted = match target.split(['-', '_']).next().unwrap_or_default() {
        "fa" => ArabicScriptLanguage::Persian,
        "ar" => ArabicScriptLanguage::Arabic,
        _ => return false,
    };
    arabic_script_language(texts) == Some(wanted)
}

/// Common characters written differently in Simplified and Traditional
/// Chinese; either list appearing settles which one a Han sheet is in.
const SIMPLIFIED_ONLY: &str = "爱国这为来时过还进远运达选边连个们么对开关闭问间闻阅队阳阴际陆陈随难云电风飞饭饮馆马鸟鱼龙书长门闪闭闲";
const TRADITIONAL_ONLY: &str = "愛國這為來時過還進遠運達選邊連個們麼對開關閉問間聞閱隊陽陰際陸陳隨難雲電風飛飯飲館馬鳥魚龍書長門閃閑";

fn is_kana(letter: char) -> bool {
    matches!(letter as u32, 0x3040..=0x30ff)
}

fn system_of(letter: char) -> WritingSystem {
    match letter as u32 {
        0x3400..=0x4dbf | 0x4e00..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af => {
            WritingSystem::Chinese
        }
        0x1100..=0x11ff | 0x3130..=0x318f | 0xa960..=0xa97f | 0xac00..=0xd7af | 0xd7b0..=0xd7ff => {
            WritingSystem::Korean
        }
        0x0400..=0x052f | 0x1c80..=0x1c8f | 0x2de0..=0x2dff | 0xa640..=0xa69f => {
            WritingSystem::Cyrillic
        }
        0x0370..=0x03ff | 0x1f00..=0x1fff => WritingSystem::Greek,
        0x0600..=0x06ff | 0x0750..=0x077f | 0x08a0..=0x08ff | 0xfb50..=0xfdff | 0xfe70..=0xfeff => {
            WritingSystem::Arabic
        }
        _ => WritingSystem::Other,
    }
}

fn latin(letter: char) -> bool {
    matches!(
        letter as u32,
        0x0041..=0x024f | 0x1d00..=0x1eff | 0x2c60..=0x2c7f | 0xa720..=0xa7ff | 0xab30..=0xab6f
    )
}

/// The most characters of joined lines one Google request carries. Longer songs split at
/// line boundaries, so no line is ever cut in half.
const GOOGLE_CHUNK: usize = 4000;

/// The free Google Translate endpoint, which needs no key.
const GOOGLE_URL: &str = "https://translate.googleapis.com/translate_a/single";

/// The Gemini API root, with the model name appended per request.
const GEMINI_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";

/// OpenAI's own API root, which every OpenAI run uses.
const OPENAI_BASE: &str = "https://api.openai.com/v1";

/// The Gemini model every Gemini run uses.
const GEMINI_MODEL: &str = "gemini-3.5-flash-lite";

/// The OpenAI model every OpenAI run uses.
const OPENAI_MODEL: &str = "gpt-6-luna";

/// The instruction every AI provider gets, asking for a translation line by line.
fn instruction(target_name: &str) -> String {
    format!(
        "Translate each line of the following song lyrics to {target_name}, one line at a time. \
         Keep the same number of lines and the same order, with exactly one translation per line. \
         Do not add explanations, numbering, or extra lines. \
         Leave lines that contain only symbols unchanged."
    )
}

/// Translates a lyrics sheet into the target language, answering one entry
/// per line of the sheet -- a synced sheet's lines, or the lines of a plain
/// sheet's text -- with blanks where a line needs no translation. Secondary
/// lanes are left alone. A sheet with nothing to translate, or one already
/// in the target language, answers a translation of blanks with no network
/// call, so the kept answer stops it being sent again. A run that
/// translates nothing answers blanks the same way.
pub async fn translate_sheet(
    lyrics: &Lyrics,
    request: &TranslateRequest,
    http: &reqwest::Client,
) -> anyhow::Result<Translation> {
    let target = request.target_tag();
    let texts: Vec<String> = match lyrics {
        Lyrics::Synced { lines } => lines.iter().map(|line| line.text.clone()).collect(),
        Lyrics::Plain { text, .. } => text.lines().map(str::to_owned).collect(),
    };
    if !translatable_sheet(&texts, target) {
        return Ok(Translation::new(vec![None; texts.len()]));
    }
    Ok(Translation::new(
        translate_lines(&texts, request, http).await?,
    ))
}

/// Translates `lines` into the target language, answering one entry per line in
/// order: `None` for a line with nothing to translate, `Some` for a translated one.
/// Lines with nothing to translate are never sent to the provider; only the
/// translatable lines go, and the answers are mapped back by position. An answer
/// that only repeats its line is dropped: lyrics already in the target language
/// have nothing to show under the line.
pub async fn translate_lines(
    lines: &[String],
    request: &TranslateRequest,
    http: &reqwest::Client,
) -> anyhow::Result<Vec<Option<String>>> {
    let mut translated: Vec<Option<String>> = vec![None; lines.len()];
    let (wanted, repeats) = unique_lines(lines);
    if wanted.is_empty() {
        return Ok(translated);
    }
    let answers = match request.provider {
        Provider::Google => translate_google(&wanted, request, http).await?,
        Provider::Gemini => translate_gemini(&wanted, request, http).await?,
        Provider::OpenAI | Provider::OpenAiCompatible => {
            translate_openai(&wanted, request, http).await?
        }
    };
    debug_assert_eq!(answers.len(), wanted.len());
    for ((index, original), answer) in wanted.iter().zip(&answers) {
        translated[*index] = drop_identical(original, answer.clone());
    }
    for (index, first) in repeats {
        translated[index] = translated[wanted[first].0].clone();
    }
    Ok(translated)
}

/// The lines worth sending, each distinct line once, with the places its repeats
/// stand: choruses repeat, and every repeat would otherwise spend the provider's
/// quota on the same words. Answers map back to every repeat by position.
type UniqueLines<'a> = (Vec<(usize, &'a str)>, Vec<(usize, usize)>);

fn unique_lines(lines: &[String]) -> UniqueLines<'_> {
    let mut wanted: Vec<(usize, &str)> = Vec::new();
    let mut repeats: Vec<(usize, usize)> = Vec::new();
    for (index, line) in lines
        .iter()
        .enumerate()
        .filter(|(_, line)| translatable(line))
    {
        match wanted.iter().position(|(_, held)| *held == line.as_str()) {
            Some(first) => repeats.push((index, first)),
            None => wanted.push((index, line.as_str())),
        }
    }
    (wanted, repeats)
}

/// Drops an answer that only repeats the line it was asked to translate, so lyrics
/// already in the target language show nothing under the line.
fn drop_identical(original: &str, answer: Option<String>) -> Option<String> {
    answer.filter(|answer| answer.trim() != original.trim())
}

/// Whether a sheet is worth sending at all: at least one line holds a letter, and the
/// lyrics are not already in the target language -- neither by the target
/// language's own script making up most of every letter, nor, for Persian
/// and Arabic, by their letters and common words. A target with no script of
/// its own, such as English, can never be told apart this way, so those sheets are
/// always sent and an answer that only repeats a line is dropped instead.
fn translatable_sheet(texts: &[String], target: &str) -> bool {
    texts.iter().any(|text| translatable(text))
        && !target_script_dominates(texts, target)
        && !already_persian_or_arabic(texts, target)
}

/// Whether a line holds anything worth translating: at least one letter. Empty lines and
/// lines of only symbols, music notes, punctuation, or brackets are left alone.
fn translatable(text: &str) -> bool {
    text.chars().any(char::is_alphabetic)
}

/// The translatable lines joined with newlines, for a provider that takes the whole song
/// in one request.
fn join_lines(wanted: &[(usize, &str)]) -> String {
    wanted
        .iter()
        .map(|line| line.1)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Logs when an AI answer holds a different number of lines than were sent, a silent
/// misalignment signal. Only the counts are logged, never lyrics text.
fn log_line_mismatch(name: &str, answer: &str, wanted: usize) {
    let lines = answer.lines().count();
    if lines != wanted {
        log::debug!("lyrics: {name} answered {lines} lines for {wanted} wanted");
    }
}

/// Splits a joined answer back into `count` lines, answering `None` when the answer holds
/// a different number of lines than were sent. Blank lines become `None`.
fn align_exact(answer: &str, count: usize) -> Option<Vec<Option<String>>> {
    let mut lines: Vec<&str> = answer.lines().collect();
    while lines.first().is_some_and(|line| line.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    (lines.len() == count).then(|| lines.into_iter().map(clean_line).collect())
}

/// An AI answer whose line count differs from what was sent cannot be mapped
/// back without shifting translations onto the wrong lines, so it fails as an
/// unexpected shape instead of being aligned by position.
fn align_ai(name: &str, answer: &str, count: usize) -> anyhow::Result<Vec<Option<String>>> {
    log_line_mismatch(name, answer, count);
    align_exact(answer, count)
        .ok_or_else(|| anyhow::Error::new(KindedError(FailureKind::UnexpectedShape, None)))
}

/// Whether a custom server address may carry the saved key: HTTPS anywhere, or
/// plain HTTP only on this machine, where nothing crosses a network.
pub fn secure_base_url(base: &str) -> bool {
    reqwest::Url::parse(base.trim()).is_ok_and(|url| secure_url(&url))
}

/// Whether `url` may carry the saved key and the lyric text: HTTPS anywhere,
/// or plain HTTP only to this machine, with no credentials in the address
/// that could disguise the real host.
fn secure_url(url: &reqwest::Url) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => {
            url.username().is_empty()
                && url.password().is_none()
                && matches!(
                    url.host_str(),
                    Some("localhost" | "127.0.0.1" | "::1" | "[::1]")
                )
        }
        _ => false,
    }
}

/// Trims a translated line, answering `None` for one that holds nothing.
fn clean_line(line: &str) -> Option<String> {
    let line = line.trim();
    (!line.is_empty()).then(|| line.to_owned())
}

/// Collapses a one-line answer into a single line, joining any stray newlines with a
/// space, so a translated line never spills onto the next one. Blank answers become
/// `None`.
fn single_line(answer: &str) -> Option<String> {
    let line = answer
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!line.is_empty()).then_some(line)
}

/// Translates `wanted` through the free Google endpoint, in chunks of at most
/// [`GOOGLE_CHUNK`] characters joined with newlines. A chunk whose answer cannot be split
/// back into the lines that were sent is retried line by line. A line that still fails
/// stays `None`; when every line fails, the whole run fails. A rate limit fails the
/// whole run at once, even when earlier chunks translated: a partial answer would
/// count the sheet as translated and block the retry the rate limit is owed.
async fn translate_google(
    wanted: &[(usize, &str)],
    request: &TranslateRequest,
    http: &reqwest::Client,
) -> anyhow::Result<Vec<Option<String>>> {
    let target = google_code(request.target_tag());
    let mut translated = Vec::with_capacity(wanted.len());
    let mut first_failure: Option<(FailureKind, Option<Duration>)> = None;
    for chunk in chunk_lines(wanted) {
        let joined = chunk.join("\n");
        match google_answer(http, &joined, target).await {
            Ok(body) => {
                let aligned =
                    parse_google_body(&body).and_then(|answer| align_exact(&answer, chunk.len()));
                match aligned {
                    Some(lines) => translated.extend(lines),
                    None => {
                        let line_failure =
                            translate_google_line_by_line(http, &chunk, target, &mut translated)
                                .await;
                        if let Some((FailureKind::Status(429), delay)) = line_failure {
                            return Err(anyhow::Error::new(KindedError(
                                FailureKind::Status(429),
                                delay,
                            )));
                        }
                        if first_failure.is_none() {
                            first_failure = line_failure;
                        }
                    }
                }
            }
            Err(error) => {
                // The endpoint itself failed, so retrying line by line would only repeat
                // the failure. The chunk stays untranslated, and the first failure's
                // kind is kept so the caller can say why the run failed.
                let kind = FailureKind::from_error(&error).unwrap_or(FailureKind::Unknown);
                let delay = failure_delay(&error);
                if kind.is_rate_limited() {
                    return Err(anyhow::Error::new(KindedError(kind, delay)));
                }
                log::debug!("lyrics: google chunk failed: {}", kind.token());
                if first_failure.is_none() {
                    first_failure = Some((kind, delay));
                }
                translated.extend(std::iter::repeat_n(None, chunk.len()));
            }
        }
    }
    if !translated.is_empty() && translated.iter().all(Option::is_none) {
        let (kind, delay) = first_failure.unwrap_or((FailureKind::GoogleUnparseable, None));
        return Err(anyhow::Error::new(KindedError(kind, delay)));
    }
    if let Some((kind, _)) = first_failure {
        log::warn!("lyrics: google translation is partial: {}", kind.token());
        // A partial answer from a request that never completed is worth one
        // more try for the missing lines only, instead of keeping the gap
        // for good.
        if kind.is_retryable() {
            let missing: Vec<usize> = translated
                .iter()
                .enumerate()
                .filter(|(_, line)| line.is_none())
                .map(|(index, _)| index)
                .collect();
            for index in missing {
                if let Ok(body) = google_answer(http, wanted[index].1, target).await
                    && let Some(answer) =
                        parse_google_body(&body).and_then(|answer| single_line(&answer))
                {
                    translated[index] = Some(answer);
                }
            }
        }
    }
    Ok(translated)
}

/// Groups the translatable lines into chunks of at most [`GOOGLE_CHUNK`] characters when
/// joined with newlines, splitting only at line boundaries. A single line longer than the
/// limit goes on its own.
fn chunk_lines<'a>(wanted: &[(usize, &'a str)]) -> Vec<Vec<&'a str>> {
    let mut chunks: Vec<Vec<&str>> = Vec::new();
    let mut chunk: Vec<&str> = Vec::new();
    let mut width = 0usize;
    for &(_, text) in wanted {
        let line = text.chars().count();
        let joined = width + line + usize::from(!chunk.is_empty());
        if !chunk.is_empty() && joined > GOOGLE_CHUNK {
            chunks.push(std::mem::take(&mut chunk));
            width = 0;
        }
        if !chunk.is_empty() {
            width += 1;
        }
        chunk.push(text);
        width += line;
    }
    if !chunk.is_empty() {
        chunks.push(chunk);
    }
    chunks
}

/// Translates each line of a chunk on its own, after the joined answer could not be split
/// back. A line whose answer cannot be read stays `None` without failing the rest, but
/// the first request failure stops the chunk: the endpoint, not the line, is the
/// problem. Answers the first failure's kind and asked-for wait, if any, so the caller
/// can say why the run failed instead of blaming an unreadable answer.
async fn translate_google_line_by_line(
    http: &reqwest::Client,
    chunk: &[&str],
    target: &str,
    translated: &mut Vec<Option<String>>,
) -> Option<(FailureKind, Option<Duration>)> {
    for (index, &line) in chunk.iter().enumerate() {
        match google_answer(http, line, target).await {
            Ok(body) => {
                let answer = parse_google_body(&body).and_then(|answer| single_line(&answer));
                translated.push(answer);
            }
            Err(error) => {
                let kind = FailureKind::from_error(&error).unwrap_or(FailureKind::Unknown);
                log::debug!("lyrics: google line failed: {}", kind.token());
                translated.extend(std::iter::repeat_n(None, chunk.len() - index));
                return Some((kind, failure_delay(&error)));
            }
        }
    }
    None
}

/// Asks the free Google endpoint to translate `text`, answering the raw response body.
/// An error status answers a classified error carrying the wait the endpoint asked
/// for, read before the response is dropped: the usual error helper throws the
/// headers away with it.
async fn google_answer(http: &reqwest::Client, text: &str, target: &str) -> anyhow::Result<String> {
    let response = http
        .post(GOOGLE_URL)
        .query(&[
            ("client", "gtx"),
            ("sl", "auto"),
            ("tl", target),
            ("hl", target),
            ("dt", "t"),
            ("dt", "at"),
            ("dt", "bd"),
            ("dt", "ex"),
            ("dt", "ld"),
            ("dt", "md"),
            ("dt", "qca"),
            ("dt", "rw"),
            ("dt", "rm"),
            ("dt", "ss"),
            ("ie", "UTF-8"),
            ("oe", "UTF-8"),
        ])
        .form(&[("q", text)])
        .send()
        .await
        .context("Google Translate request failed")?;
    if let Some(error) = status_error(response.status(), response.headers()) {
        return Err(error);
    }
    let body = bounded_body(response)
        .await
        .context("Google Translate request failed")?;
    String::from_utf8(body).context("Google Translate request failed")
}

/// The wait a provider asked for, when it named one in seconds. The HTTP-date form of
/// the header is not read: a date is only ever a longer wait than the caller would
/// sit through anyway.
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let asked = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    let seconds = asked.trim().parse::<u64>().ok()?;
    // Capped: a hostile or broken server must not park the retry for hours.
    Some(Duration::from_secs(seconds.min(120)))
}

/// The classified error an error status answers, carrying the wait the provider
/// asked for. The headers are read here, before the response is consumed: the
/// usual `error_for_status` helper drops them, and a rate limit's `Retry-After`
/// would be lost with them. `None` means the status is not an error.
fn status_error(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> Option<anyhow::Error> {
    (status.is_redirection() || status.is_client_error() || status.is_server_error()).then(|| {
        anyhow::Error::new(KindedError(
            FailureKind::Status(status.as_u16()),
            retry_after(headers),
        ))
    })
}

/// Reads an AI provider's JSON answer, answering a classified error carrying
/// any wait the provider asked for when the status is an error.
async fn checked_json(
    response: reqwest::Response,
    name: &str,
) -> anyhow::Result<serde_json::Value> {
    if let Some(error) = status_error(response.status(), response.headers()) {
        return Err(error);
    }
    let body = bounded_body(response)
        .await
        .with_context(|| format!("{name} request failed"))?;
    serde_json::from_slice(&body).with_context(|| format!("{name} request failed"))
}

/// Reads the translation out of a Google response body. The usual shape is an array whose
/// first element holds the translated segments, each segment's first element being its
/// translated text; the alternate shape is an object with a `sentences` array of `trans`
/// fields. Either way the pieces join in order. `None` means neither shape matched.
fn parse_google_body(body: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    parse_google_segments(&value).or_else(|| parse_google_sentences(&value))
}

fn parse_google_segments(value: &serde_json::Value) -> Option<String> {
    let segments = value.get(0)?.as_array()?;
    let mut translated = String::new();
    for segment in segments {
        let Some(text) = segment.get(0).and_then(serde_json::Value::as_str) else {
            continue;
        };
        translated.push_str(text);
    }
    Some(translated)
}

fn parse_google_sentences(value: &serde_json::Value) -> Option<String> {
    let sentences = value.get("sentences")?.as_array()?;
    let mut translated = String::new();
    for sentence in sentences {
        let Some(text) = sentence.get("trans").and_then(serde_json::Value::as_str) else {
            continue;
        };
        translated.push_str(text);
    }
    Some(translated)
}

/// Translates `wanted` through Gemini, in a single request carrying every line. The key
/// comes from the app's credentials storage and never appears in an error or a log line.
async fn translate_gemini(
    wanted: &[(usize, &str)],
    request: &TranslateRequest,
    http: &reqwest::Client,
) -> anyhow::Result<Vec<Option<String>>> {
    let key = request
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .context("Gemini needs an API key in Settings")?
        .to_owned();
    // Gemini always uses its own model: the model name in Settings belongs to the
    // OpenAI-compatible provider, and a stale one here used to ask for a model that
    // does not exist.
    let url = format!("{GEMINI_URL}/{GEMINI_MODEL}:generateContent");
    let prompt = format!(
        "{}\n\n{}",
        instruction(language_name(request.target_tag())),
        join_lines(wanted)
    );
    let response = http
        .post(url)
        .header("x-goog-api-key", key)
        .json(&serde_json::json!({
            "contents": [{ "parts": [{ "text": prompt }] }],
            "generationConfig": { "temperature": 0 },
        }))
        .send()
        .await
        .context("Gemini request failed")?;
    let body = checked_json(response, "Gemini").await?;
    let candidate = body
        .get("candidates")
        .and_then(serde_json::Value::as_array)
        .and_then(|candidates| candidates.first())
        .context("Gemini answered in an unexpected shape")?;
    // A blocked prompt or a cut-short answer is neither a shape the code
    // misunderstands nor a key problem: the provider refused this text, or ran
    // out of room.
    let blocked = body
        .get("promptFeedback")
        .and_then(|feedback| feedback.get("blockReason"))
        .and_then(serde_json::Value::as_str)
        .is_some()
        || matches!(
            candidate
                .get("finishReason")
                .and_then(serde_json::Value::as_str),
            Some("SAFETY") | Some("MAX_TOKENS")
        );
    if blocked {
        return Err(anyhow::Error::new(KindedError(FailureKind::Blocked, None)));
    }
    let parts = candidate
        .get("content")
        .and_then(|content| content.get("parts"))
        .and_then(serde_json::Value::as_array)
        .context("Gemini answered in an unexpected shape")?;
    let mut answer = String::new();
    for part in parts {
        if let Some(text) = part.get("text").and_then(serde_json::Value::as_str) {
            answer.push_str(text);
        }
    }
    if answer.is_empty() {
        anyhow::bail!("Gemini answered in an unexpected shape");
    }
    align_ai("Gemini", &answer, wanted.len())
}

/// Translates `wanted` through OpenAI or an OpenAI-compatible endpoint, in a single
/// request carrying every line. An OpenAI-compatible endpoint needs both a base URL and a
/// model name in Settings; OpenAI's own endpoint always uses its own. The key
/// comes from the app's credentials storage and never appears in an error or a log line.
async fn translate_openai(
    wanted: &[(usize, &str)],
    request: &TranslateRequest,
    http: &reqwest::Client,
) -> anyhow::Result<Vec<Option<String>>> {
    let provider = request.provider;
    let name = provider.name();
    // Only the OpenAI-compatible provider reads the base URL and model name from
    // Settings: OpenAI always uses its own endpoint and model, so a stale custom
    // server can neither redirect it nor ask it for a model it does not serve.
    let base = match provider {
        Provider::OpenAiCompatible => {
            let base = request.base_url.trim();
            if base.is_empty() {
                anyhow::bail!("OpenAI-compatible needs a base URL in Settings");
            }
            if !secure_base_url(base) {
                return Err(anyhow::Error::new(KindedError(
                    FailureKind::InsecureBaseUrl,
                    None,
                )));
            }
            base
        }
        _ => OPENAI_BASE,
    };
    let model = match provider {
        Provider::OpenAiCompatible => {
            let model = request.model.trim();
            if model.is_empty() {
                anyhow::bail!("OpenAI-compatible needs a model name in Settings");
            }
            model
        }
        _ => OPENAI_MODEL,
    };
    // A blank key is no key, and a key pasted with spaces around it is the
    // key without them: neither should read as a rejected key.
    let key = request
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .with_context(|| format!("{name} needs an API key in Settings"))?
        .to_owned();
    let base = base.trim_end_matches('/');
    let base = base.strip_suffix("/chat/completions").unwrap_or(base);
    let url = format!("{base}/chat/completions");
    let mut payload = serde_json::json!({
        "model": model,
        "temperature": 0,
        "messages": [
            { "role": "system", "content": instruction(language_name(request.target_tag())) },
            { "role": "user", "content": join_lines(wanted) },
        ],
    });
    // A reasoning model turns `temperature` down unless it is told not to reason.
    // Only OpenAI's own model is told: the compatible path names its own model,
    // which may not be a reasoning one at all.
    if provider == Provider::OpenAI && model.starts_with("gpt-6") {
        payload["reasoning_effort"] = serde_json::json!("none");
    }
    let response = http
        .post(url)
        .bearer_auth(key)
        .json(&payload)
        .send()
        .await
        .with_context(|| format!("{name} request failed"))?;
    let body = checked_json(response, name).await?;
    let answer = openai_answer(&body, name)?;
    align_ai(name, &answer, wanted.len())
}

/// Reads the answer out of an OpenAI-shaped response body. A cut-short answer
/// is refused before its text is read: `finish_reason: "length"` means the
/// provider ran out of output room, so the text can end mid-sentence while
/// still holding the wanted number of lines, and caching it would keep the
/// incomplete translation. A content-filtered answer is refused the same way,
/// as the Gemini path refuses a blocked one.
fn openai_answer(body: &serde_json::Value, name: &str) -> anyhow::Result<String> {
    let choice = body
        .get("choices")
        .and_then(serde_json::Value::as_array)
        .and_then(|choices| choices.first())
        .with_context(|| format!("{name} answered in an unexpected shape"))?;
    if matches!(
        choice
            .get("finish_reason")
            .and_then(serde_json::Value::as_str),
        Some("length") | Some("content_filter")
    ) {
        return Err(anyhow::Error::new(KindedError(FailureKind::Blocked, None)));
    }
    let content = choice
        .get("message")
        .and_then(|message| message.get("content"))
        .with_context(|| format!("{name} answered in an unexpected shape"))?;
    // The answer is usually one string; some endpoints send its parts instead.
    match content {
        serde_json::Value::String(text) => Ok(text.clone()),
        serde_json::Value::Array(parts) => Ok(parts
            .iter()
            .filter_map(|part| part.get("text").and_then(serde_json::Value::as_str))
            .collect()),
        _ => anyhow::bail!("{} answered in an unexpected shape", name),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use music::{Lyrics, LyricsLine, Voice};

    use super::*;

    fn line(text: &str) -> LyricsLine {
        LyricsLine {
            start: Duration::ZERO,
            end: None,
            text: text.to_owned(),
            romanized: None,
            words: None,
            secondary: Vec::new(),
            voice: Voice::Lead,
        }
    }

    fn request(target: &str) -> TranslateRequest {
        TranslateRequest {
            target: target.to_owned(),
            ..TranslateRequest::default()
        }
    }

    fn client() -> reqwest::Client {
        // reqwest is built without a crypto provider, so a client built before one is
        // installed panics. The app installs ring at startup; a test binary does not,
        // so the tests install it here. A second install only means another test got
        // there first.
        rustls::crypto::ring::default_provider()
            .install_default()
            .ok();
        reqwest::Client::new()
    }

    #[test]
    fn a_redirect_is_an_error_not_a_hop() {
        // The client follows no redirects, so a 3xx reaches the status check:
        // it must fail there rather than parse the redirect body as an answer,
        // and the key never travels to the redirect's host.
        let headers = reqwest::header::HeaderMap::new();
        assert!(status_error(reqwest::StatusCode::FOUND, &headers).is_some());
        assert!(status_error(reqwest::StatusCode::OK, &headers).is_none());
    }

    #[test]
    fn a_repeated_line_is_sent_once() {
        let lines: Vec<String> = ["chorus", "verse", "chorus", "♪", "chorus"]
            .iter()
            .map(|line| line.to_string())
            .collect();
        let (wanted, repeats) = unique_lines(&lines);
        assert_eq!(wanted, vec![(0, "chorus"), (1, "verse")]);
        assert_eq!(repeats, vec![(2, 0), (4, 0)]);
    }

    #[test]
    fn the_cache_identity_separates_providers_and_servers() {
        let google = TranslateRequest::default();
        let gemini = TranslateRequest {
            provider: Provider::Gemini,
            ..TranslateRequest::default()
        };
        let custom = TranslateRequest {
            provider: Provider::OpenAiCompatible,
            base_url: "https://example.com/v1/".to_owned(),
            model: "model-a".to_owned(),
            ..TranslateRequest::default()
        };
        let other_model = TranslateRequest {
            model: "model-b".to_owned(),
            ..custom.clone()
        };
        assert_ne!(google.cache_identity(), gemini.cache_identity());
        assert_ne!(gemini.cache_identity(), custom.cache_identity());
        assert_ne!(custom.cache_identity(), other_model.cache_identity());
        // The key never separates cache entries: a new key for the same provider
        // keeps the translations already kept.
        let rekeyed = TranslateRequest {
            api_key: Some("secret".to_owned()),
            ..gemini.clone()
        };
        assert_eq!(gemini.cache_identity(), rekeyed.cache_identity());
        assert!(!rekeyed.cache_identity().contains("secret"));
        // An address and model that would run together under a plain
        // separator still tell their setups apart.
        let colon_model = TranslateRequest {
            provider: Provider::OpenAiCompatible,
            base_url: "https://relay.example/v1".to_owned(),
            model: "foo:bar".to_owned(),
            ..TranslateRequest::default()
        };
        let colon_base = TranslateRequest {
            provider: Provider::OpenAiCompatible,
            base_url: "https://relay.example/v1:foo".to_owned(),
            model: "bar".to_owned(),
            ..TranslateRequest::default()
        };
        assert_ne!(colon_model.cache_identity(), colon_base.cache_identity());
        // Scheme and host case name the same server, so they share one
        // identity instead of spending a second request; path case does not.
        let shouted = TranslateRequest {
            provider: Provider::OpenAiCompatible,
            base_url: "HTTPS://Example.COM/v1/".to_owned(),
            model: "model-a".to_owned(),
            ..TranslateRequest::default()
        };
        assert_eq!(custom.cache_identity(), shouted.cache_identity());
        let other_path = TranslateRequest {
            base_url: "https://example.com/V1".to_owned(),
            ..shouted
        };
        assert_ne!(custom.cache_identity(), other_path.cache_identity());
    }

    #[test]
    fn an_error_status_keeps_the_wait_the_provider_asked_for() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::RETRY_AFTER,
            reqwest::header::HeaderValue::from_static("120"),
        );
        let error = status_error(reqwest::StatusCode::TOO_MANY_REQUESTS, &headers)
            .expect("a 429 is an error status");
        assert_eq!(
            classify_error(&error, &TranslateRequest::default()),
            FailureKind::Status(429)
        );
        assert_eq!(failure_delay(&error), Some(Duration::from_secs(120)));
        assert!(status_error(reqwest::StatusCode::OK, &headers).is_none());
    }

    #[test]
    fn a_cut_short_openai_answer_is_refused() {
        // The wanted number of lines is there, but the second ends
        // mid-sentence: the answer is refused, never aligned or cached.
        let body = serde_json::json!({
            "choices": [{
                "finish_reason": "length",
                "message": { "content": "Bonjour le monde\nJe me" },
            }],
        });
        let error = openai_answer(&body, "OpenAI").expect_err("a truncated answer fails");
        assert_eq!(
            classify_error(&error, &TranslateRequest::default()),
            FailureKind::Blocked
        );
        let body = serde_json::json!({
            "choices": [{
                "finish_reason": "stop",
                "message": { "content": "Bonjour le monde\nJe me souviens" },
            }],
        });
        assert_eq!(
            openai_answer(&body, "OpenAI").unwrap(),
            "Bonjour le monde\nJe me souviens"
        );
    }

    #[test]
    fn only_google_needs_no_key() {
        assert_eq!(Provider::Google.name(), "Google Translate");
        assert!(!Provider::Google.needs_key());
        assert_eq!(Provider::Gemini.name(), "Gemini");
        assert!(Provider::Gemini.needs_key());
        assert_eq!(Provider::OpenAI.name(), "OpenAI");
        assert!(Provider::OpenAI.needs_key());
        assert_eq!(Provider::OpenAiCompatible.name(), "OpenAI-compatible");
        assert!(Provider::OpenAiCompatible.needs_key());
        assert_eq!(Provider::default(), Provider::Google);
    }

    #[test]
    fn failure_kinds_log_a_single_token() {
        assert_eq!(FailureKind::Connect.token(), "connect");
        assert_eq!(FailureKind::Timeout.token(), "timeout");
        assert_eq!(FailureKind::Status(403).token(), "http-403");
        assert_eq!(FailureKind::Decode.token(), "decode");
        assert_eq!(FailureKind::NoKey.token(), "no-key");
        assert_eq!(FailureKind::NoBaseUrl.token(), "no-base-url");
        assert_eq!(FailureKind::NoModel.token(), "no-model");
        assert_eq!(FailureKind::UnexpectedShape.token(), "unexpected-shape");
        assert_eq!(FailureKind::GoogleUnparseable.token(), "google-unparseable");
        assert_eq!(FailureKind::Blocked.token(), "blocked");
        assert_eq!(FailureKind::Cancelled.token(), "cancelled");
        assert_eq!(FailureKind::Unknown.token(), "unknown");
    }

    #[test]
    fn only_key_failures_blame_the_key() {
        assert!(FailureKind::NoKey.is_key_error());
        assert!(FailureKind::Status(401).is_key_error());
        assert!(FailureKind::Status(403).is_key_error());
        assert!(!FailureKind::Status(404).is_key_error());
        assert!(!FailureKind::Status(429).is_key_error());
        assert!(!FailureKind::Connect.is_key_error());
        assert!(!FailureKind::Timeout.is_key_error());
        assert!(!FailureKind::GoogleUnparseable.is_key_error());
        assert!(!FailureKind::Blocked.is_key_error());
    }

    #[test]
    fn only_unfinished_requests_are_retried() {
        assert!(FailureKind::Connect.is_retryable());
        assert!(FailureKind::Timeout.is_retryable());
        assert!(!FailureKind::Status(403).is_retryable());
        assert!(!FailureKind::Status(429).is_retryable());
        assert!(!FailureKind::NoKey.is_retryable());
        assert!(!FailureKind::UnexpectedShape.is_retryable());
        assert!(!FailureKind::Blocked.is_retryable());
    }

    #[test]
    fn only_rate_limits_are_rate_limited() {
        assert!(FailureKind::Status(429).is_rate_limited());
        assert!(!FailureKind::Status(403).is_rate_limited());
        assert!(!FailureKind::Status(404).is_rate_limited());
        assert!(!FailureKind::Connect.is_rate_limited());
        assert!(!FailureKind::Timeout.is_rate_limited());
        assert!(!FailureKind::Blocked.is_rate_limited());
    }

    #[test]
    fn a_classified_failure_survives_the_error_chain() {
        let error = anyhow::Error::new(KindedError(FailureKind::Connect, None));
        assert_eq!(
            classify_error(&error, &TranslateRequest::default()),
            FailureKind::Connect
        );
    }

    #[test]
    fn an_empty_target_means_english() {
        assert_eq!(TranslateRequest::default().target_tag(), "en");
        assert_eq!(request("fa").target_tag(), "fa");
        assert_eq!(request("  zh-CN ").target_tag(), "zh-CN");
    }

    #[test]
    fn google_keeps_chinese_regions_and_trims_the_rest() {
        assert_eq!(google_code("zh-CN"), "zh-CN");
        assert_eq!(google_code("zh-TW"), "zh-TW");
        assert_eq!(google_code("pt-BR"), "pt");
        assert_eq!(google_code("en-US"), "en");
        assert_eq!(google_code("fa"), "fa");
    }

    #[test]
    fn target_languages_have_names_for_the_instruction() {
        assert_eq!(language_name("fa"), "Persian");
        assert_eq!(language_name("zh-CN"), "Chinese (Simplified)");
        assert_eq!(language_name("pt-BR"), "Portuguese (Brazil)");
        assert_eq!(language_name("en-US"), "English");
        assert_eq!(language_name("xx"), "xx");
    }

    #[test]
    fn target_languages_have_a_script_when_they_have_one_of_their_own() {
        assert_eq!(script_for_tag("ja"), Some(WritingSystem::Japanese));
        assert_eq!(script_for_tag("zh-CN"), Some(WritingSystem::Chinese));
        assert_eq!(script_for_tag("ko"), Some(WritingSystem::Korean));
        // Shared scripts identify no single language.
        assert_eq!(script_for_tag("ru"), None);
        assert_eq!(script_for_tag("uk"), None);
        assert_eq!(script_for_tag("fa"), None);
        assert_eq!(script_for_tag("ar"), None);
        assert_eq!(script_for_tag("el"), Some(WritingSystem::Greek));
        assert_eq!(script_for_tag("en-US"), None);
        assert_eq!(script_for_tag("fr"), None);
    }

    #[test]
    fn a_foreign_fragment_does_not_make_the_sheet_that_language() {
        // Mostly English with a Greek chorus still translates into Greek.
        let mixed = vec![
            "We were dancing in the summer rain all night long".to_owned(),
            "αγάπη μου".to_owned(),
        ];
        assert!(translatable_sheet(&mixed, "el"));
        assert!(!target_script_dominates(&mixed, "el"));
        // One Japanese word does not make an English song Japanese.
        let mixed = vec![
            "We were dancing in the summer rain all night long".to_owned(),
            "ありがとう".to_owned(),
        ];
        assert!(translatable_sheet(&mixed, "ja"));
        // A sheet that really is mostly Greek is left alone.
        let greek = vec!["αγάπη μου, έλα κοντά μου απόψε".to_owned()];
        assert!(target_script_dominates(&greek, "el"));
        assert!(!translatable_sheet(&greek, "el"));
        // Japanese kana and kanji count together.
        let japanese = vec!["東京の夜に君と歩いた".to_owned()];
        assert!(target_script_dominates(&japanese, "ja"));
        assert!(!translatable_sheet(&japanese, "ja"));
    }

    #[test]
    fn simplified_and_traditional_chinese_are_told_apart() {
        let simplified = vec!["我爱你，这是一个美丽的夜晚".to_owned()];
        assert!(!translatable_sheet(&simplified, "zh-CN"));
        assert!(translatable_sheet(&simplified, "zh-TW"));
        let traditional = vec!["我愛你，這是一個美麗的夜晚".to_owned()];
        assert!(!translatable_sheet(&traditional, "zh-TW"));
        assert!(translatable_sheet(&traditional, "zh-CN"));
        // The script subtags name the same two variants.
        assert!(!translatable_sheet(&simplified, "zh-Hans"));
        assert!(translatable_sheet(&simplified, "zh-Hant"));
        assert!(!translatable_sheet(&traditional, "zh-Hant"));
        assert!(translatable_sheet(&traditional, "zh-Hans"));
        assert_eq!(google_code("zh-Hans"), "zh-CN");
        assert_eq!(google_code("zh-Hant"), "zh-TW");
        assert_eq!(language_name("zh-Hans"), "Chinese (Simplified)");
        assert_eq!(language_name("zh-Hant"), "Chinese (Traditional)");
        // A Chinese sheet carries no kana, so it is not already Japanese;
        // neither is one with a stray kana in it.
        assert!(translatable_sheet(&simplified, "ja"));
        let stray = vec!["我爱你这是一个美丽的夜晚あ".to_owned()];
        assert!(translatable_sheet(&stray, "ja"));
    }

    #[test]
    fn lyrics_already_in_the_target_language_are_not_sent() {
        let arabic = vec!["مرحبا بالعالم".to_owned(), "هذه أغنية".to_owned()];
        assert!(translatable_sheet(&arabic, "fa"));
        assert!(translatable_sheet(&arabic, "zh-CN"));
        let chinese = vec!["你好世界".to_owned()];
        assert!(!translatable_sheet(&chinese, "zh-CN"));
        assert!(translatable_sheet(&chinese, "fa"));
        let latin = vec!["Hello world".to_owned()];
        assert!(translatable_sheet(&latin, "en-US"));
        assert!(translatable_sheet(&latin, "fa"));
    }

    #[test]
    fn an_answer_that_only_repeats_its_line_is_not_a_translation() {
        assert_eq!(drop_identical("Hello", Some("Hello".to_owned())), None);
        assert_eq!(drop_identical("Hello", Some("  Hello  ".to_owned())), None);
        assert_eq!(
            drop_identical("Hello", Some("Bonjour".to_owned())),
            Some("Bonjour".to_owned())
        );
        assert_eq!(drop_identical("Hello", None), None);
    }

    #[test]
    fn parses_the_usual_google_shape() {
        let body =
            r#"[[["Hola","Hello",null,null,10],[" mundo"," world",null,null,10]],null,"en"]"#;
        assert_eq!(parse_google_body(body).as_deref(), Some("Hola mundo"));
    }

    #[test]
    fn google_segments_without_text_are_skipped() {
        let body = r#"[[["one","1",null,null,10],[null,"2",null,null,10],["three","3",null,null,10]],null,"en"]"#;
        assert_eq!(parse_google_body(body).as_deref(), Some("onethree"));
    }

    #[test]
    fn parses_the_sentences_google_shape() {
        let body =
            r#"{"sentences":[{"trans":"Hola","orig":"Hello"},{"trans":" mundo","orig":" world"}]}"#;
        assert_eq!(parse_google_body(body).as_deref(), Some("Hola mundo"));
    }

    #[test]
    fn an_unknown_google_shape_parses_to_nothing() {
        assert_eq!(parse_google_body("not json"), None);
        assert_eq!(parse_google_body("{}"), None);
        assert_eq!(parse_google_body("[]"), None);
    }

    #[test]
    fn a_joined_answer_with_the_wrong_line_count_does_not_align() {
        assert_eq!(
            align_exact("one\ntwo", 2),
            Some(vec![Some("one".to_owned()), Some("two".to_owned())])
        );
        assert_eq!(align_exact("one", 2), None);
        assert_eq!(align_exact("one\ntwo\nthree", 2), None);
        assert_eq!(
            align_exact("one\n  \nthree", 3),
            Some(vec![Some("one".to_owned()), None, Some("three".to_owned())])
        );
    }

    #[test]
    fn an_ai_answer_with_a_shifted_line_count_fails() {
        assert!(align_ai("test", "one", 2).is_err());
        assert!(align_ai("test", "one\ntwo\nthree", 2).is_err());
        // Blank lines around the answer are not lines of their own.
        assert_eq!(
            align_ai("test", "\ntranslation one\ntranslation two", 2).unwrap(),
            vec![
                Some("translation one".to_owned()),
                Some("translation two".to_owned())
            ]
        );
    }

    #[test]
    fn a_custom_server_must_be_https_or_local() {
        assert!(secure_base_url("https://relay.example/v1"));
        assert!(secure_base_url("http://localhost:8080/v1"));
        assert!(secure_base_url("http://127.0.0.1:8080"));
        assert!(!secure_base_url("http://relay.example/v1"));
        assert!(!secure_base_url("relay.example/v1"));
        assert!(secure_base_url("http://[::1]:8080/v1"));
        // Credentials in the address cannot disguise a remote host as local.
        assert!(!secure_base_url("http://localhost:pw@relay.example/v1"));
    }

    #[test]
    fn shared_scripts_still_translate() {
        let arabic = vec!["\u{627}\u{644}\u{633}\u{644}\u{627}\u{645}".to_owned()];
        assert!(translatable_sheet(&arabic, "fa"));
        let russian = vec!["\u{43f}\u{440}\u{438}\u{432}\u{435}\u{442}".to_owned()];
        assert!(translatable_sheet(&russian, "uk"));
    }

    #[test]
    fn persian_and_arabic_are_told_apart() {
        // Colloquial Persian is not sent for a Persian target, so it cannot
        // come back as formal Persian, but it is sent for an Arabic one.
        let persian = vec!["حسرتش تو خوابمه".to_owned(), "هر شب به یاد توام".to_owned()];
        assert!(!translatable_sheet(&persian, "fa"));
        assert!(translatable_sheet(&persian, "ar"));
        // Persian-only letters and the non-joiner settle it too.
        let persian = vec!["چشم‌های تو پر از گریه است".to_owned()];
        assert!(!translatable_sheet(&persian, "fa"));
        assert!(translatable_sheet(&persian, "ar"));
        // Arabic is sent for a Persian target and left alone for Arabic.
        let arabic = vec!["مرحبا بالعالم".to_owned(), "هذه أغنية".to_owned()];
        assert!(translatable_sheet(&arabic, "fa"));
        assert!(!translatable_sheet(&arabic, "ar"));
        let arabic = vec!["أنا أحبك يا حبيبي".to_owned()];
        assert!(translatable_sheet(&arabic, "fa"));
        assert!(!translatable_sheet(&arabic, "ar"));
        // A mostly-English sheet with a Persian chorus still translates.
        let mixed = vec![
            "We were dancing in the summer rain all night long".to_owned(),
            "حسرتش تو خوابمه".to_owned(),
        ];
        assert!(translatable_sheet(&mixed, "fa"));
    }

    #[test]
    fn only_lines_with_a_letter_are_translatable() {
        assert!(translatable("Hello world"));
        assert!(translatable("Déjà vu"));
        assert!(translatable("你好"));
        assert!(translatable("[Chorus] sing"));
        assert!(!translatable(""));
        assert!(!translatable("   "));
        assert!(!translatable("♪ ♫"));
        assert!(!translatable("... !!!"));
        assert!(!translatable("[...]"));
        assert!(!translatable("123"));
    }

    #[test]
    fn long_songs_split_at_line_boundaries() {
        let wanted: Vec<(usize, &str)> = vec![(0, "aaa"), (1, "bbb"), (2, "ccc")];
        assert_eq!(chunk_lines(&wanted), vec![vec!["aaa", "bbb", "ccc"]]);

        let long = "x".repeat(GOOGLE_CHUNK);
        let wanted: Vec<(usize, &str)> = vec![(0, long.as_str()), (1, "short")];
        let chunks = chunk_lines(&wanted);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0], vec![long.as_str()]);
        assert_eq!(chunks[1], vec!["short"]);
    }

    #[tokio::test]
    async fn untranslatable_lines_are_never_sent() {
        let http = client();
        let lines = vec!["♪".to_owned(), "...".to_owned()];
        let translated = translate_lines(&lines, &request("fa"), &http)
            .await
            .expect("lines with nothing to translate need no provider");
        assert_eq!(translated, vec![None, None]);
    }

    #[tokio::test]
    async fn arabic_script_lyrics_are_sent_for_a_persian_target() {
        // Arabic and Persian share a script, not a language, so the sheet is
        // not skipped: with no key for Gemini it fails instead of returning
        // untouched.
        let lyrics = Lyrics::Synced {
            lines: vec![line("مرحبا بالعالم"), line("هذه أغنية")].into(),
        };
        let http = client();
        let mut request = request("fa");
        request.provider = Provider::Gemini;
        assert!(translate_sheet(&lyrics, &request, &http).await.is_err());
    }

    #[tokio::test]
    async fn persian_lyrics_come_back_untouched_for_a_persian_target() {
        let lyrics = Lyrics::Synced {
            lines: vec![line("حسرتش تو خوابمه"), line("هر شب به یاد توام")].into(),
        };
        let http = client();
        let mut request = request("fa");
        request.provider = Provider::Gemini;
        let translated = translate_sheet(&lyrics, &request, &http)
            .await
            .expect("skipped sheets do not fail");
        assert_eq!(translated, Translation::new(vec![None, None]));
    }

    #[tokio::test]
    async fn chinese_lyrics_come_back_untouched_for_a_chinese_target() {
        let lyrics = Lyrics::Synced {
            lines: vec![line("你好世界"), line("这是一首歌")].into(),
        };
        let http = client();
        let translated = translate_sheet(&lyrics, &request("zh-CN"), &http)
            .await
            .expect("skipped sheets do not fail");
        assert_eq!(translated, Translation::new(vec![None, None]));
    }

    #[tokio::test]
    async fn plain_lyrics_in_the_target_script_come_back_untouched() {
        let lyrics = Lyrics::Plain {
            text: "你好世界\n这是一首歌".to_owned(),
            romanized: None,
        };
        let http = client();
        let translated = translate_sheet(&lyrics, &request("zh-CN"), &http)
            .await
            .expect("skipped sheets do not fail");
        assert_eq!(translated, Translation::new(vec![None, None]));
    }

    #[tokio::test]
    async fn a_sheet_with_nothing_to_translate_comes_back_untouched() {
        let lyrics = Lyrics::Synced {
            lines: vec![line("♪"), line("...")].into(),
        };
        let http = client();
        let translated = translate_sheet(&lyrics, &request("fa"), &http)
            .await
            .expect("skipped sheets do not fail");
        assert_eq!(translated, Translation::new(vec![None, None]));
    }
}
