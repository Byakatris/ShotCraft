use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_GOOGLE_CHARS: usize = 4000;
const MAX_MYMEMORY_CHARS: usize = 480;
const MAX_RESPONSE_BYTES: u64 = 256 * 1024;
const MAX_CACHE_ENTRIES: usize = 256;
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

static HTTP_AGENT: OnceLock<ureq::Agent> = OnceLock::new();
static TRANSLATION_CACHE: OnceLock<Mutex<HashMap<(String, TranslateLang), TranslationResult>>> =
    OnceLock::new();

/// Target languages supported by the bundled Roboto font subset (Latin, Latin-Ext-A, Cyrillic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslateLang {
    Uk,
    En,
    Pl,
    De,
    Fr,
    Es,
    It,
    Pt,
    Tr,
    Nl,
    Cs,
    Sk,
    Ro,
    Sv,
}

impl TranslateLang {
    pub const ALL: [Self; 14] = [
        Self::Uk,
        Self::En,
        Self::Pl,
        Self::De,
        Self::Fr,
        Self::Es,
        Self::It,
        Self::Pt,
        Self::Tr,
        Self::Nl,
        Self::Cs,
        Self::Sk,
        Self::Ro,
        Self::Sv,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::Uk => "uk",
            Self::En => "en",
            Self::Pl => "pl",
            Self::De => "de",
            Self::Fr => "fr",
            Self::Es => "es",
            Self::It => "it",
            Self::Pt => "pt",
            Self::Tr => "tr",
            Self::Nl => "nl",
            Self::Cs => "cs",
            Self::Sk => "sk",
            Self::Ro => "ro",
            Self::Sv => "sv",
        }
    }

    pub const fn short_code(self) -> &'static str {
        match self {
            Self::Uk => "UK",
            Self::En => "EN",
            Self::Pl => "PL",
            Self::De => "DE",
            Self::Fr => "FR",
            Self::Es => "ES",
            Self::It => "IT",
            Self::Pt => "PT",
            Self::Tr => "TR",
            Self::Nl => "NL",
            Self::Cs => "CS",
            Self::Sk => "SK",
            Self::Ro => "RO",
            Self::Sv => "SV",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Uk => "Українська",
            Self::En => "English",
            Self::Pl => "Polski",
            Self::De => "Deutsch",
            Self::Fr => "Français",
            Self::Es => "Español",
            Self::It => "Italiano",
            Self::Pt => "Português",
            Self::Tr => "Türkçe",
            Self::Nl => "Nederlands",
            Self::Cs => "Čeština",
            Self::Sk => "Slovenčina",
            Self::Ro => "Română",
            Self::Sv => "Svenska",
        }
    }

    pub fn from_code(s: &str) -> Self {
        let lower = s.trim().to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|l| l.code() == lower)
            .unwrap_or(Self::En)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationResult {
    pub translated_text: String,
    pub detected_lang: Option<String>,
    pub target_lang: TranslateLang,
}

/// RFC-3986 percent-encoding keeping only unreserved bytes `[A-Za-z0-9._~-]` literal.
fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'-') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn truncate_chars(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => &text[..idx],
        None => text,
    }
}

fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn http_agent() -> &'static ureq::Agent {
    HTTP_AGENT.get_or_init(|| {
        let builder = ureq::Agent::config_builder()
            .https_only(true)
            .http_status_as_error(false)
            .max_redirects(2)
            .no_delay(true)
            .max_idle_connections(8)
            .max_idle_connections_per_host(4)
            .max_idle_age(Duration::from_secs(90))
            .timeout_connect(Some(Duration::from_secs(3)))
            .timeout_global(Some(Duration::from_secs(5)))
            .user_agent(BROWSER_USER_AGENT);

        #[cfg(any(target_os = "windows", target_os = "macos"))]
        let builder = builder.tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        );

        builder.build().into()
    })
}

fn cache_store() -> &'static Mutex<HashMap<(String, TranslateLang), TranslationResult>> {
    TRANSLATION_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Fast 0 ms lookup returning either a cached result or a passthrough for non-alphabetic text.
pub fn lookup_cached_translation(text: &str, target: TranslateLang) -> Option<TranslationResult> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.chars().any(char::is_alphabetic) {
        return Some(TranslationResult {
            translated_text: trimmed.to_string(),
            detected_lang: None,
            target_lang: target,
        });
    }
    let map = cache_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    map.get(&(trimmed.to_string(), target)).cloned()
}

fn store_cached_translation(text: &str, target: TranslateLang, res: &TranslationResult) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut map = cache_store()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if map.len() >= MAX_CACHE_ENTRIES {
        map.clear();
    }
    map.insert((trimmed.to_string(), target), res.clone());
}

fn normalize_detected_lang(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let primary = trimmed.split(['-', '_']).next().unwrap_or(trimmed).trim();
    if primary.is_empty() || primary.eq_ignore_ascii_case("auto") || primary.eq_ignore_ascii_case("autodetect") {
        return None;
    }
    Some(primary.to_ascii_uppercase())
}

fn parse_google_response(
    body: &str,
    original_text: &str,
    target: TranslateLang,
) -> Result<TranslationResult, String> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| format!("Invalid translation JSON: {e}"))?;
    let detected_lang = normalize_detected_lang(root.get(2).and_then(Value::as_str));
    let same_lang = detected_lang.as_deref() == Some(target.short_code());

    let Some(segments) = root.get(0).and_then(Value::as_array) else {
        if same_lang {
            return Ok(TranslationResult {
                translated_text: original_text.to_string(),
                detected_lang,
                target_lang: target,
            });
        }
        return Err("Translation response missing segments".to_string());
    };

    let mut translated = String::new();
    for seg in segments {
        if let Some(chunk) = seg.get(0).and_then(Value::as_str) {
            translated.push_str(chunk);
        }
    }
    let translated_text = translated.trim().to_string();
    if translated_text.is_empty() {
        if same_lang {
            return Ok(TranslationResult {
                translated_text: original_text.to_string(),
                detected_lang,
                target_lang: target,
            });
        }
        return Err("Empty translation received".to_string());
    }

    Ok(TranslationResult {
        translated_text,
        detected_lang,
        target_lang: target,
    })
}

fn parse_google_clients5_response(
    body: &str,
    original_text: &str,
    target: TranslateLang,
) -> Result<TranslationResult, String> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| format!("Invalid clients5 JSON: {e}"))?;
    let items = root
        .as_array()
        .ok_or_else(|| "clients5 response is not an array".to_string())?;

    let mut translated = String::new();
    let mut detected_lang: Option<String> = None;

    for item in items {
        if let Some(s) = item.as_str() {
            translated.push_str(s);
        } else if let Some(pair) = item.as_array() {
            if let Some(s) = pair.first().and_then(Value::as_str) {
                translated.push_str(s);
            }
            if detected_lang.is_none() {
                detected_lang = normalize_detected_lang(pair.get(1).and_then(Value::as_str));
            }
        }
    }

    let same_lang = detected_lang.as_deref() == Some(target.short_code());
    let translated_text = translated.trim().to_string();
    if translated_text.is_empty() {
        if same_lang {
            return Ok(TranslationResult {
                translated_text: original_text.to_string(),
                detected_lang,
                target_lang: target,
            });
        }
        return Err("Empty clients5 translation".to_string());
    }

    Ok(TranslationResult {
        translated_text,
        detected_lang,
        target_lang: target,
    })
}

fn parse_mymemory_response(
    body: &str,
    original_text: &str,
    target: TranslateLang,
) -> Result<TranslationResult, String> {
    let root: Value =
        serde_json::from_str(body).map_err(|e| format!("Invalid fallback JSON: {e}"))?;
    let details_upper = root
        .get("responseDetails")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_uppercase();
    let resp_data = root.get("responseData");
    let raw_translated = resp_data
        .and_then(|d| d.get("translatedText"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    let translated_upper = raw_translated.to_ascii_uppercase();

    // MyMemory returns responseStatus "403" with this message when autodetect matches target.
    if details_upper.contains("PLEASE SELECT TWO DISTINCT LANGUAGES")
        || translated_upper.contains("PLEASE SELECT TWO DISTINCT LANGUAGES")
    {
        return Ok(TranslationResult {
            translated_text: original_text.to_string(),
            detected_lang: Some(target.short_code().to_string()),
            target_lang: target,
        });
    }

    let status = root.get("responseStatus").and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    });
    if status != Some(200) {
        let details = root
            .get("responseDetails")
            .and_then(Value::as_str)
            .unwrap_or("unexpected status");
        return Err(format!("Fallback status {:?}: {details}", status));
    }

    let resp_data =
        resp_data.ok_or_else(|| "Fallback response missing responseData".to_string())?;
    let translated_text = decode_html_entities(raw_translated);
    if translated_text.is_empty() {
        return Err("Empty fallback translation".to_string());
    }
    if translated_upper.contains("INVALID LANGUAGE PAIR")
        || translated_upper.contains("MYMEMORY WARNING:")
        || translated_upper.contains("QUERY LENGTH LIMIT EXCEEDED")
    {
        return Err(translated_text);
    }

    let detected_lang = normalize_detected_lang(
        resp_data.get("detectedLanguage").and_then(Value::as_str),
    );
    Ok(TranslationResult {
        translated_text,
        detected_lang,
        target_lang: target,
    })
}

fn translate_google(
    agent: &ureq::Agent,
    text: &str,
    target: TranslateLang,
) -> Result<(TranslationResult, bool), String> {
    let clipped = truncate_chars(text, MAX_GOOGLE_CHARS);
    let truncated = clipped.len() < text.len();
    let url = format!(
        "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={}&dt=t",
        target.code(),
    );
    let form_body = format!("q={}", percent_encode(clipped));
    let mut res = agent
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(&form_body)
        .map_err(|e| format!("Google request failed: {e}"))?;
    let status = res.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("Google HTTP {status}"));
    }
    let body = res
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .read_to_string()
        .map_err(|e| format!("Google read failed: {e}"))?;
    parse_google_response(&body, text, target).map(|r| (r, truncated))
}

fn translate_google_clients5(
    agent: &ureq::Agent,
    text: &str,
    target: TranslateLang,
) -> Result<(TranslationResult, bool), String> {
    let clipped = truncate_chars(text, MAX_GOOGLE_CHARS);
    let truncated = clipped.len() < text.len();
    let url = format!(
        "https://clients5.google.com/translate_a/t?client=dict-chrome-ex&sl=auto&tl={}",
        target.code(),
    );
    let form_body = format!("q={}", percent_encode(clipped));
    let mut res = agent
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(&form_body)
        .map_err(|e| format!("Google clients5 request failed: {e}"))?;
    let status = res.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("Google clients5 HTTP {status}"));
    }
    let body = res
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .read_to_string()
        .map_err(|e| format!("Google clients5 read failed: {e}"))?;
    parse_google_clients5_response(&body, text, target).map(|r| (r, truncated))
}

fn translate_mymemory(
    agent: &ureq::Agent,
    text: &str,
    target: TranslateLang,
) -> Result<(TranslationResult, bool), String> {
    let clipped = truncate_utf8_bytes(text, MAX_MYMEMORY_CHARS);
    let truncated = clipped.len() < text.len();
    let url = format!(
        "https://api.mymemory.translated.net/get?q={}&langpair=autodetect|{}",
        percent_encode(clipped),
        target.code()
    );
    let mut res = agent
        .get(&url)
        .call()
        .map_err(|e| format!("MyMemory request failed: {e}"))?;
    let status = res.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("MyMemory HTTP {status}"));
    }
    let body = res
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE_BYTES)
        .read_to_string()
        .map_err(|e| format!("MyMemory read failed: {e}"))?;
    parse_mymemory_response(&body, text, target).map(|r| (r, truncated))
}

/// Translate `text` into `target` with cooperative cancellation between fallback providers.
pub fn translate_text_cancellable(
    text: &str,
    target: TranslateLang,
    cancel: &AtomicBool,
) -> Result<TranslationResult, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Empty text".to_string());
    }
    if let Some(cached) = lookup_cached_translation(trimmed, target) {
        return Ok(cached);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".to_string());
    }
    let agent = http_agent();
    let (res, truncated) = match translate_google(agent, trimmed, target) {
        Ok(ok) => Ok(ok),
        Err(google_err) => {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".to_string());
            }
            match translate_google_clients5(agent, trimmed, target) {
                Ok(ok) => Ok(ok),
                Err(c5_err) => {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("Cancelled".to_string());
                    }
                    match translate_mymemory(agent, trimmed, target) {
                        Ok(ok) => Ok(ok),
                        Err(mm_err) => Err(format!("{google_err}; {c5_err}; {mm_err}")),
                    }
                }
            }
        }
    }?;
    if !truncated {
        store_cached_translation(trimmed, target, &res);
    }
    Ok(res)
}

/// Translate `text` into `target` using cache/fast-path, then Google (`gtx`, `clients5`) and MyMemory fallback.
#[cfg_attr(not(test), allow(dead_code))]
pub fn translate_text(text: &str, target: TranslateLang) -> Result<TranslationResult, String> {
    let cancel = AtomicBool::new(false);
    translate_text_cancellable(text, target, &cancel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encode_utf8_cyrillic_and_punctuation() {
        assert_eq!(percent_encode("A-Z_a.z~0"), "A-Z_a.z~0");
        assert_eq!(
            percent_encode("Hey Денис, what's up?\n"),
            "Hey%20%D0%94%D0%B5%D0%BD%D0%B8%D1%81%2C%20what%27s%20up%3F%0A"
        );
        assert_eq!(percent_encode("a&b=c+d#e"), "a%26b%3Dc%2Bd%23e");
    }

    #[test]
    fn parse_google_response_joins_multiline_segments_and_detected_lang() {
        let payload = r#"[
            [
                ["Привіт Денис,\n", "Hey Денис,\n", null, null, 3],
                ["що збудуємо сьогодні?", "what should we build today?", null, null, 3]
            ],
            null,
            "en"
        ]"#;
        let res = parse_google_response(payload, "Hey Денис,\nwhat should we build today?", TranslateLang::Uk).unwrap();
        assert_eq!(res.translated_text, "Привіт Денис,\nщо збудуємо сьогодні?");
        assert_eq!(res.detected_lang.as_deref(), Some("EN"));
        assert_eq!(res.target_lang, TranslateLang::Uk);
    }

    #[test]
    fn parse_google_response_handles_null_segments_for_same_lang() {
        let payload = r#"[null, null, "en"]"#;
        let res = parse_google_response(payload, "Hello world", TranslateLang::En).unwrap();
        assert_eq!(res.translated_text, "Hello world");
        assert_eq!(res.detected_lang.as_deref(), Some("EN"));
        assert_eq!(res.target_lang, TranslateLang::En);
        assert!(parse_google_response(payload, "Hello world", TranslateLang::Uk).is_err());
    }

    #[test]
    fn parse_google_clients5_response_handles_auto_and_plain_arrays() {
        let auto_payload = r#"[["Привіт світ","en"]]"#;
        let res = parse_google_clients5_response(auto_payload, "Hello world", TranslateLang::Uk).unwrap();
        assert_eq!(res.translated_text, "Привіт світ");
        assert_eq!(res.detected_lang.as_deref(), Some("EN"));
        assert_eq!(res.target_lang, TranslateLang::Uk);

        let plain_payload = r#"["Hello world"]"#;
        let res2 = parse_google_clients5_response(plain_payload, "Hello world", TranslateLang::En).unwrap();
        assert_eq!(res2.translated_text, "Hello world");
        assert_eq!(res2.detected_lang, None);
    }

    #[test]
    fn parse_mymemory_response_handles_ok_same_lang_and_error() {
        let ok = r#"{
            "responseData": {
                "translatedText": "Привіт, світе!",
                "detectedLanguage": "en-US"
            },
            "responseStatus": 200
        }"#;
        let res = parse_mymemory_response(ok, "Hello, world!", TranslateLang::Uk).unwrap();
        assert_eq!(res.translated_text, "Привіт, світе!");
        assert_eq!(res.detected_lang.as_deref(), Some("EN"));

        let same_lang = r#"{
            "responseData": {"translatedText": "PLEASE SELECT TWO DISTINCT LANGUAGES"},
            "responseDetails": "PLEASE SELECT TWO DISTINCT LANGUAGES",
            "responseStatus": "403"
        }"#;
        let res_same =
            parse_mymemory_response(same_lang, "Chess - Play & Learn", TranslateLang::En).unwrap();
        assert_eq!(res_same.translated_text, "Chess - Play & Learn");
        assert_eq!(res_same.detected_lang.as_deref(), Some("EN"));
        assert_eq!(res_same.target_lang, TranslateLang::En);

        let err_status = r#"{
            "responseData": {"translatedText": "QUOTA EXCEEDED"},
            "responseStatus": 429,
            "responseDetails": "Quota exceeded"
        }"#;
        assert!(parse_mymemory_response(err_status, "Hello", TranslateLang::Uk).is_err());

        let err_pair = r#"{
            "responseData": {"translatedText": "INVALID LANGUAGE PAIR"},
            "responseStatus": 200
        }"#;
        assert!(parse_mymemory_response(err_pair, "Hello", TranslateLang::Uk).is_err());
    }

    #[test]
    fn translate_lang_roundtrip_and_fallback() {
        assert_eq!(TranslateLang::ALL.len(), 14);
        for lang in TranslateLang::ALL {
            assert_eq!(TranslateLang::from_code(lang.code()), lang);
            assert_eq!(lang.short_code(), lang.code().to_ascii_uppercase());
            assert!(!lang.label().is_empty());
        }
        assert_eq!(TranslateLang::from_code("ja"), TranslateLang::En);
    }

    #[test]
    fn non_alphabetic_text_returns_instantly_without_network() {
        let r1 = translate_text("5:32", TranslateLang::Uk).unwrap();
        assert_eq!(r1.translated_text, "5:32");
        assert_eq!(r1.detected_lang, None);
        assert_eq!(r1.target_lang, TranslateLang::Uk);

        let r2 = translate_text("123.45", TranslateLang::En).unwrap();
        assert_eq!(r2.translated_text, "123.45");
        assert_eq!(r2.target_lang, TranslateLang::En);
    }

    #[test]
    fn process_cache_roundtrips_and_hits_by_target_lang() {
        let key = "__shotcraft_unit_cache_probe__";
        let sample = TranslationResult {
            translated_text: "Тестовий переклад".to_string(),
            detected_lang: Some("EN".to_string()),
            target_lang: TranslateLang::Uk,
        };
        store_cached_translation(key, TranslateLang::Uk, &sample);
        assert_eq!(lookup_cached_translation(key, TranslateLang::Uk), Some(sample));
        assert_eq!(lookup_cached_translation(key, TranslateLang::De), None);
    }

    #[test]
    fn mymemory_rejects_http200_warnings_and_decodes_entities() {
        let warn = r#"{"responseStatus":200,"responseData":{"translatedText":"MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS"}}"#;
        assert!(parse_mymemory_response(warn, "hi", TranslateLang::Uk).is_err());
        let qlen = r#"{"responseStatus":200,"responseData":{"translatedText":"QUERY LENGTH LIMIT EXCEEDED. MAX ALLOWED QUERY : 500 CHARS"}}"#;
        assert!(parse_mymemory_response(qlen, "hi", TranslateLang::Uk).is_err());
        let ent = r#"{"responseStatus":200,"responseData":{"translatedText":"Tom &amp; Jerry&#39;s &quot;show&quot;","detectedLanguage":"en"}}"#;
        let ok = parse_mymemory_response(ent, "src", TranslateLang::Uk).unwrap();
        assert_eq!(ok.translated_text, "Tom & Jerry's \"show\"");
        assert_eq!(truncate_utf8_bytes("Привіт", 5), "Пр");
    }

    #[test]
    fn translate_cancellable_aborts_immediately_when_flagged() {
        let cancel = AtomicBool::new(true);
        let err = translate_text_cancellable("Hello world", TranslateLang::Uk, &cancel).unwrap_err();
        assert_eq!(err, "Cancelled");
    }

    #[test]
    #[ignore = "Live HTTPS translation check against Google Translate / MyMemory"]
    fn verify_live_translation() {
        let t0 = std::time::Instant::now();
        let res = translate_text("Hey Денис, what should we build today?", TranslateLang::Uk)
            .expect("live translation should succeed");
        let cold_ms = t0.elapsed().as_millis();
        println!("Live cold ({cold_ms} ms): {res:?}");
        assert!(!res.translated_text.is_empty());
        assert_eq!(res.target_lang, TranslateLang::Uk);

        let t1 = std::time::Instant::now();
        let res2 = translate_text("Good morning, how are you?", TranslateLang::Uk)
            .expect("warm keep-alive translation should succeed");
        let warm_ms = t1.elapsed().as_millis();
        println!("Live warm ({warm_ms} ms): {res2:?}");
        assert!(!res2.translated_text.is_empty());
    }

    #[test]
    #[ignore = "Live HTTPS same-language EN->EN check"]
    fn verify_live_same_language_en_to_en() {
        let res = translate_text("Chess - Play & Learn", TranslateLang::En)
            .expect("same-language translation should succeed");
        println!("Live EN->EN result: {res:?}");
        assert!(res.translated_text.contains("Chess"));
        assert_eq!(res.target_lang, TranslateLang::En);
    }
}
