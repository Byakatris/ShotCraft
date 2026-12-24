#![cfg_attr(
    not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
    allow(dead_code)
)]
#![cfg_attr(target_os = "macos", allow(dead_code))]

use std::collections::HashMap;

use crate::settings::Language;

use super::preprocess::rect_overlap_ratio;
use super::{active_lang_bcp47, NormalizedLine, NormalizedWord, TextOrientation};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum ScriptFamily {
    Latin,
    Cyrillic,
    Greek,
    Cjk,
    Arabic,
    Hebrew,
    Other,
}

/// Returns the lowercase primary language subtag (e.g. `"uk-UA"` -> `"uk"`).
pub(super) fn primary_subtag(tag: &str) -> String {
    tag.split(['-', '_'])
        .next()
        .unwrap_or(tag)
        .to_ascii_lowercase()
}

/// Maps a BCP-47 tag (or Tesseract 3-letter code) to its primary `ScriptFamily`.
pub(super) fn lang_script_family(tag: &str) -> ScriptFamily {
    match primary_subtag(tag).as_str() {
        "uk" | "ukr" | "ru" | "rus" | "bg" | "bul" | "sr" | "srp" | "be" | "bel" | "mk"
        | "mkd" => ScriptFamily::Cyrillic,
        "en" | "eng" | "de" | "deu" | "fr" | "fra" | "es" | "spa" | "pl" | "pol" | "it"
        | "ita" | "pt" | "por" | "tr" | "tur" | "nl" | "nld" | "cs" | "ces" | "sk" | "slk"
        | "ro" | "ron" | "hu" | "hun" | "sv" | "swe" | "da" | "dan" | "no" | "nor" | "fi"
        | "fin" | "vi" | "vie" | "id" | "ind" | "hr" | "sl" | "et" | "lv" | "lt" => {
            ScriptFamily::Latin
        }
        "el" | "ell" => ScriptFamily::Greek,
        "zh" | "chi" | "ja" | "jpn" | "ko" | "kor" => ScriptFamily::Cjk,
        "ar" | "ara" | "fa" | "fas" | "ur" | "urd" => ScriptFamily::Arabic,
        "he" | "heb" | "iw" => ScriptFamily::Hebrew,
        _ => ScriptFamily::Other,
    }
}

fn char_script(ch: char) -> ScriptFamily {
    let cp = ch as u32;
    if ch.is_ascii_alphabetic()
        || (0x00C0..=0x024F).contains(&cp)
        || (0x1E00..=0x1EFF).contains(&cp)
    {
        ScriptFamily::Latin
    } else if (0x0400..=0x052F).contains(&cp) {
        ScriptFamily::Cyrillic
    } else if (0x0370..=0x03FF).contains(&cp) {
        ScriptFamily::Greek
    } else if (0x0590..=0x05FF).contains(&cp) {
        ScriptFamily::Hebrew
    } else if (0x0600..=0x06FF).contains(&cp) {
        ScriptFamily::Arabic
    } else if (0x4E00..=0x9FFF).contains(&cp)
        || (0x3040..=0x30FF).contains(&cp)
        || (0xAC00..=0xD7AF).contains(&cp)
    {
        ScriptFamily::Cjk
    } else {
        ScriptFamily::Other
    }
}

fn is_vowel(ch: char) -> bool {
    matches!(
        ch,
        'a' | 'e'
            | 'i'
            | 'o'
            | 'u'
            | 'y'
            | 'A'
            | 'E'
            | 'I'
            | 'O'
            | 'U'
            | 'Y'
            | 'à'
            | 'á'
            | 'â'
            | 'ã'
            | 'ä'
            | 'å'
            | 'æ'
            | 'è'
            | 'é'
            | 'ê'
            | 'ë'
            | 'ì'
            | 'í'
            | 'î'
            | 'ï'
            | 'ò'
            | 'ó'
            | 'ô'
            | 'õ'
            | 'ö'
            | 'ø'
            | 'ù'
            | 'ú'
            | 'û'
            | 'ü'
            | 'ý'
            | 'ÿ'
            | 'ą'
            | 'ę'
            | 'À'
            | 'Á'
            | 'Â'
            | 'Ã'
            | 'Ä'
            | 'Å'
            | 'Æ'
            | 'È'
            | 'É'
            | 'Ê'
            | 'Ë'
            | 'Ì'
            | 'Í'
            | 'Î'
            | 'Ï'
            | 'Ò'
            | 'Ó'
            | 'Ô'
            | 'Õ'
            | 'Ö'
            | 'Ø'
            | 'Ù'
            | 'Ú'
            | 'Û'
            | 'Ü'
            | 'Ý'
            | 'Ą'
            | 'Ę'
            | 'а'
            | 'е'
            | 'є'
            | 'и'
            | 'і'
            | 'ї'
            | 'о'
            | 'у'
            | 'ю'
            | 'я'
            | 'ы'
            | 'э'
            | 'ё'
            | 'А'
            | 'Е'
            | 'Є'
            | 'И'
            | 'І'
            | 'Ї'
            | 'О'
            | 'У'
            | 'Ю'
            | 'Я'
            | 'Ы'
            | 'Э'
            | 'Ё'
    )
}

fn has_lang_specific_char(core: &str, primary_lang: &str) -> bool {
    match primary_lang {
        "uk" | "ukr" => core.chars().any(|c| matches!(c, 'і' | 'І' | 'ї' | 'Ї' | 'є' | 'Є' | 'ґ' | 'Ґ')),
        "ru" | "rus" => core.chars().any(|c| matches!(c, 'ы' | 'Ы' | 'э' | 'Э' | 'ё' | 'Ё' | 'ъ' | 'Ъ')),
        "pl" | "pol" => core.chars().any(|c| {
            matches!(
                c,
                'ą' | 'Ą' | 'ć' | 'Ć' | 'ę' | 'Ę' | 'ł' | 'Ł' | 'ń' | 'Ń' | 'ó' | 'Ó' | 'ś' | 'Ś' | 'ź' | 'Ź' | 'ż' | 'Ż'
            )
        }),
        "de" | "deu" => core.chars().any(|c| matches!(c, 'ä' | 'Ä' | 'ö' | 'Ö' | 'ü' | 'Ü' | 'ß')),
        "fr" | "fra" => core.chars().any(|c| {
            matches!(
                c,
                'à' | 'À' | 'â' | 'Â' | 'æ' | 'Æ' | 'ç' | 'Ç' | 'è' | 'È' | 'é' | 'É' | 'ê' | 'Ê' | 'ë' | 'Ë' | 'î' | 'Î' | 'ï' | 'Ï' | 'ô' | 'Ô' | 'œ' | 'Œ' | 'ù' | 'Ù' | 'û' | 'Û' | 'ü' | 'Ü' | 'ÿ' | 'Ÿ'
            )
        }),
        "es" | "spa" => core.chars().any(|c| matches!(c, 'á' | 'Á' | 'é' | 'É' | 'í' | 'Í' | 'ó' | 'Ó' | 'ú' | 'Ú' | 'ü' | 'Ü' | 'ñ' | 'Ñ' | '¡' | '¿')),
        "tr" | "tur" => core.chars().any(|c| matches!(c, 'ç' | 'Ç' | 'ğ' | 'Ğ' | 'ı' | 'İ' | 'ö' | 'Ö' | 'ş' | 'Ş' | 'ü' | 'Ü')),
        "pt" | "por" => core.chars().any(|c| {
            matches!(
                c,
                'á' | 'Á' | 'à' | 'À' | 'â' | 'Â' | 'ã' | 'Ã' | 'ç' | 'Ç' | 'é' | 'É' | 'ê' | 'Ê' | 'í' | 'Í' | 'ó' | 'Ó' | 'ô' | 'Ô' | 'õ' | 'Õ' | 'ú' | 'Ú'
            )
        }),
        "it" | "ita" => core.chars().any(|c| matches!(c, 'à' | 'À' | 'è' | 'È' | 'é' | 'É' | 'ì' | 'Ì' | 'ò' | 'Ò' | 'ù' | 'Ù')),
        "cs" | "ces" | "sk" | "slk" => core.chars().any(|c| {
            matches!(
                c,
                'á' | 'č' | 'ď' | 'é' | 'ě' | 'í' | 'ň' | 'ó' | 'ř' | 'š' | 'ť' | 'ú' | 'ů' | 'ý' | 'ž'
                    | 'Á' | 'Č' | 'Ď' | 'É' | 'Ě' | 'Í' | 'Ň' | 'Ó' | 'Ř' | 'Š' | 'Ť' | 'Ú' | 'Ů' | 'Ý' | 'Ž'
            )
        }),
        _ => false,
    }
}

/// Rotates an 8-bit grayscale buffer by `orientation` (`Deg90` = 90° CW, `Deg180` = 180°, `Deg270` = 90° CCW).
pub(super) fn rotate_gray_buf(
    src: &[u8],
    w: usize,
    h: usize,
    orientation: TextOrientation,
) -> (u32, u32, Vec<u8>) {
    if w == 0 || h == 0 || src.len() < w * h {
        return (w as u32, h as u32, src.to_vec());
    }
    match orientation {
        TextOrientation::Deg0 => (w as u32, h as u32, src[..w * h].to_vec()),
        TextOrientation::Deg180 => {
            let mut dst = vec![0u8; w * h];
            for y in 0..h {
                let src_row = &src[y * w..(y + 1) * w];
                let dst_row = &mut dst[(h - 1 - y) * w..(h - y) * w];
                for x in 0..w {
                    dst_row[w - 1 - x] = src_row[x];
                }
            }
            (w as u32, h as u32, dst)
        }
        TextOrientation::Deg90 => {
            let nw = h;
            let nh = w;
            let mut dst = vec![0u8; nw * nh];
            for y in 0..h {
                let dx = h - 1 - y;
                for x in 0..w {
                    dst[x * nw + dx] = src[y * w + x];
                }
            }
            (nw as u32, nh as u32, dst)
        }
        TextOrientation::Deg270 => {
            let nw = h;
            let nh = w;
            let mut dst = vec![0u8; nw * nh];
            for y in 0..h {
                for x in 0..w {
                    let dy = w - 1 - x;
                    dst[dy * nw + y] = src[y * w + x];
                }
            }
            (nw as u32, nh as u32, dst)
        }
    }
}

/// Maps normalized `[x0, y0, x1, y1]` from the rotated image coordinate space back into the original image space.
pub(super) fn unrotate_norm_rect(r: [f32; 4], orientation: TextOrientation) -> [f32; 4] {
    let raw = match orientation {
        TextOrientation::Deg0 => r,
        TextOrientation::Deg180 => [1.0 - r[2], 1.0 - r[3], 1.0 - r[0], 1.0 - r[1]],
        TextOrientation::Deg90 => [r[1], 1.0 - r[2], r[3], 1.0 - r[0]],
        TextOrientation::Deg270 => [1.0 - r[3], r[0], 1.0 - r[1], r[2]],
    };
    let x0 = raw[0].min(raw[2]).clamp(0.0, 1.0);
    let y0 = raw[1].min(raw[3]).clamp(0.0, 1.0);
    let x1 = raw[0].max(raw[2]).clamp(0.0, 1.0);
    let y1 = raw[1].max(raw[3]).clamp(0.0, 1.0);
    [x0, y0, x1, y1]
}

/// Inverse-transforms all bounding boxes in `lines` from `orientation` back to the original screenshot space.
pub(super) fn unrotate_lines(
    mut lines: Vec<NormalizedLine>,
    orientation: TextOrientation,
) -> Vec<NormalizedLine> {
    for line in &mut lines {
        line.norm_rect = unrotate_norm_rect(line.norm_rect, orientation);
        line.orientation = orientation;
        for w in &mut line.words {
            w.norm_rect = unrotate_norm_rect(w.norm_rect, orientation);
        }
    }
    lines
}

fn strip_edge_punct(text: &str) -> &str {
    let edge = |c: char| {
        matches!(
            c,
            '.' | ','
                | ';'
                | ':'
                | '!'
                | '?'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '«'
                | '»'
                | '"'
                | '\''
                | '“'
                | '”'
                | '‘'
                | '’'
                | '…'
                | '—'
                | '–'
                | '-'
        )
    };
    text.trim().trim_matches(edge)
}

/// Computes a linguistic plausibility score for a single recognized word emitted by `engine_lang`.
/// Higher scores mean cleaner, natural, script-consistent words; OCR cross-script hallucinations
/// (like `"AeHL.1c"` for Cyrillic `"Денис."`) receive strong negative scores.
pub(super) fn score_word(text: &str, engine_lang: &str, ui_lang: Language) -> f32 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return -5.0;
    }
    let core = strip_edge_punct(trimmed);
    if core.is_empty() {
        return 0.2;
    }

    let mut script_counts: HashMap<ScriptFamily, usize> = HashMap::new();
    let mut letter_count = 0usize;
    let mut digit_count = 0usize;
    let mut vowel_count = 0usize;
    let mut upper_count = 0usize;
    let mut lower_count = 0usize;
    let mut internal_bad_punct = 0usize;
    let mut rare_cyrillic = 0usize;
    let mut case_transitions = 0usize;
    let mut prev_is_upper: Option<bool> = None;
    let mut consec_consonants = 0usize;
    let mut max_consec_consonants = 0usize;
    let mut consec_vowels = 0usize;
    let mut max_consec_vowels = 0usize;
    let mut saw_letter_then_digit_then_letter = false;
    let mut seen_letter = false;
    let mut seen_digit_after_letter = false;

    let looks_like_url_or_path = core.contains("://")
        || core.starts_with("www.")
        || core.contains('/')
        || core.contains('\\')
        || core.contains('@');

    let primary = primary_subtag(engine_lang);
    let check_east_slavic_cyr = matches!(primary.as_str(), "uk" | "ukr" | "ru" | "rus");

    for (ci, ch) in core.chars().enumerate() {
        if ch.is_alphabetic() {
            letter_count += 1;
            seen_letter = true;
            if seen_digit_after_letter {
                saw_letter_then_digit_then_letter = true;
            }
            let sc = char_script(ch);
            if sc != ScriptFamily::Other {
                *script_counts.entry(sc).or_insert(0) += 1;
            }
            if check_east_slavic_cyr
                && sc == ScriptFamily::Cyrillic
                && !matches!(
                    ch,
                    'а'..='я'
                        | 'А'..='Я'
                        | 'ё'
                        | 'Ё'
                        | 'і'
                        | 'І'
                        | 'ї'
                        | 'Ї'
                        | 'є'
                        | 'Є'
                        | 'ґ'
                        | 'Ґ'
                )
            {
                rare_cyrillic += 1;
            }
            let y_initial = ci == 0 && matches!(ch, 'y' | 'Y');
            if is_vowel(ch) && !y_initial {
                vowel_count += 1;
                consec_consonants = 0;
                if matches!(sc, ScriptFamily::Latin | ScriptFamily::Cyrillic) {
                    consec_vowels += 1;
                    max_consec_vowels = max_consec_vowels.max(consec_vowels);
                }
            } else if matches!(sc, ScriptFamily::Latin | ScriptFamily::Cyrillic) {
                consec_consonants += 1;
                max_consec_consonants = max_consec_consonants.max(consec_consonants);
                consec_vowels = 0;
            } else {
                consec_vowels = 0;
            }
            if ch.is_uppercase() {
                upper_count += 1;
                if prev_is_upper == Some(false) {
                    case_transitions += 1;
                }
                prev_is_upper = Some(true);
            } else if ch.is_lowercase() {
                lower_count += 1;
                if prev_is_upper == Some(true) {
                    case_transitions += 1;
                }
                prev_is_upper = Some(false);
            }
        } else if ch.is_ascii_digit() {
            digit_count += 1;
            if seen_letter {
                seen_digit_after_letter = true;
            }
            consec_consonants = 0;
            consec_vowels = 0;
        } else {
            consec_consonants = 0;
            consec_vowels = 0;
            if !looks_like_url_or_path
                && !matches!(ch, '\'' | '’' | '-' | '–' | '_')
            {
                internal_bad_punct += 1;
            }
        }
    }

    // Pure numeric / version / clock / unit tokens (`2026`, `v0.8.0`, `192.168.1.1`, `12:30`, `50%`).
    let is_numeric_or_version = letter_count == 0
        || (digit_count >= 1
            && letter_count <= 2
            && core
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | ':' | ',' | '-' | '+' | '%' | '°')));
    if is_numeric_or_version && digit_count > 0 && !saw_letter_then_digit_then_letter {
        return 2.2;
    }

    let mut score = 0.0_f32;
    let engine_script = lang_script_family(engine_lang);

    // 1. Script purity and alignment with recognizing engine's script
    let distinct_scripts = script_counts.len();
    if distinct_scripts >= 2 {
        score -= 3.5;
    }
    if rare_cyrillic > 0 {
        score -= 1.2 * rare_cyrillic as f32;
    }
    if let Some((&dom_script, _)) = script_counts.iter().max_by_key(|(_, c)| *c) {
        if dom_script == engine_script {
            score += 1.6;
        } else if engine_script != ScriptFamily::Other {
            score -= 0.8;
        }
    }

    // 2. Language-specific diacritic / alphabet bonus
    if has_lang_specific_char(core, &primary) {
        score += 1.2;
    }

    // 3. Internal stray punctuation (e.g. `AeHL.1c`, `в!ћ...`, `-нь•.эпио`)
    if internal_bad_punct > 0 {
        // Allow dotted acronyms/versions/domains like `e.g.` or `file.rs` only when clean lowercase
        let clean_dotted_word = internal_bad_punct == 1
            && core.contains('.')
            && digit_count == 0
            && case_transitions <= 1
            && distinct_scripts == 1;
        if !clean_dotted_word {
            score -= 2.2 * internal_bad_punct as f32;
        }
    }

    // 4. Letter+digit mashup inside a word (e.g. `AeHL.1c`, `H0cT`, `B1c`)
    if letter_count > 0 && digit_count > 0 {
        let trailing_digits_only = !saw_letter_then_digit_then_letter
            && core
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit())
                .count()
                == digit_count
            && internal_bad_punct == 0;
        if !trailing_digits_only && !looks_like_url_or_path {
            score -= 1.8;
        }
    }

    // 5. Case naturalness
    if letter_count >= 2 {
        let clean_case = case_transitions == 0
            || (case_transitions == 1
                && core.chars().next().is_some_and(|c| c.is_uppercase()));
        if clean_case {
            score += 0.6;
        } else if case_transitions >= 2 && (digit_count > 0 || internal_bad_punct > 0) {
            score -= 1.4 * (case_transitions as f32 - 1.0);
        } else if case_transitions >= 3 {
            score -= 1.1 * (case_transitions as f32 - 2.0);
        }
    }

    // 6. Vowel-consonant naturalness for non-acronym words
    let is_all_caps = upper_count == letter_count && letter_count >= 2;
    if letter_count >= 3 && !is_all_caps {
        let v_ratio = vowel_count as f32 / letter_count as f32;
        if max_consec_vowels >= 4 {
            score -= 1.5;
        } else if vowel_count == 0 && letter_count >= 4 {
            score -= 0.7;
        } else if vowel_count == letter_count {
            score -= 0.4;
        } else if letter_count >= 4 && v_ratio > 0.75 {
            score -= 0.8;
        } else if (0.15..=0.75).contains(&v_ratio) && max_consec_consonants <= 4 {
            score += 0.5;
        }
    } else if letter_count == 1 && lower_count + upper_count == 1 {
        score += 0.1;
    }

    // 7. Active UI language gentle tie-breaker
    if primary == primary_subtag(active_lang_bcp47(ui_lang)) {
        score += 0.15;
    }

    score
}

pub(super) struct EngineRun {
    pub(super) lang_tag: String,
    pub(super) orientation: TextOrientation,
    pub(super) pass_bit: u8,
    pub(super) lines: Vec<NormalizedLine>,
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
}

fn words_overlap_same_spot(a: [f32; 4], b: [f32; 4]) -> bool {
    if rect_overlap_ratio(a, b) >= 0.30 {
        return true;
    }
    let x_ov = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let y_ov = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let min_w = (a[2] - a[0]).min(b[2] - b[0]).max(1e-6);
    let min_h = (a[3] - a[1]).min(b[3] - b[1]).max(1e-6);
    x_ov >= 0.45 * min_w && y_ov >= 0.45 * min_h
}

/// Fuses results from multiple language engines and multiple orientations (`0°`, `90°`, `180°`, `270°`)
/// by clustering overlapping detections across runs and picking the linguistically cleanest candidate
/// per spatial word cluster.
pub(super) fn merge_engine_results(
    runs: Vec<EngineRun>,
    ui_lang: Language,
) -> Vec<NormalizedLine> {
    struct FlatEntry {
        run_idx: usize,
        line_idx: usize,
        word_idx: usize,
        lang_tag: String,
        orientation: TextOrientation,
        pass_bit: u8,
        word: NormalizedWord,
        word_score: f32,
    }

    let mut flat: Vec<FlatEntry> = Vec::new();
    for (run_idx, run) in runs.into_iter().enumerate() {
        for (line_idx, line) in run.lines.into_iter().enumerate() {
            for (word_idx, word) in line.words.into_iter().enumerate() {
                if word.text.trim().is_empty() {
                    continue;
                }
                let word_score = score_word(&word.text, &run.lang_tag, ui_lang);
                flat.push(FlatEntry {
                    run_idx,
                    line_idx,
                    word_idx,
                    lang_tag: run.lang_tag.clone(),
                    orientation: run.orientation,
                    pass_bit: run.pass_bit,
                    word,
                    word_score,
                });
            }
        }
    }

    if flat.is_empty() {
        return Vec::new();
    }

    let n = flat.len();
    let mut uf = UnionFind::new(n);
    for i in 0..n {
        for j in (i + 1)..n {
            if flat[i].run_idx == flat[j].run_idx {
                continue;
            }
            if words_overlap_same_spot(flat[i].word.norm_rect, flat[j].word.norm_rect) {
                uf.union(i, j);
            }
        }
    }

    let mut clusters: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        clusters.entry(uf.find(i)).or_default().push(i);
    }

    struct CandidateGroup {
        orientation: TextOrientation,
        dom_script: ScriptFamily,
        chosen_indices: Vec<usize>,
        total_score: f32,
        mean_score: f32,
        alpha_len: usize,
        joined_lower: String,
    }

    struct ClusterEval {
        bbox: [f32; 4],
        candidates: Vec<CandidateGroup>,
    }

    let dominant_script_of_words = |idxs: &[usize]| -> ScriptFamily {
        let mut counts: HashMap<ScriptFamily, usize> = HashMap::new();
        for &i in idxs {
            for ch in flat[i].word.text.chars() {
                if ch.is_alphabetic() {
                    let sc = char_script(ch);
                    if sc != ScriptFamily::Other {
                        *counts.entry(sc).or_insert(0) += 1;
                    }
                }
            }
        }
        counts
            .into_iter()
            .max_by_key(|(_, c)| *c)
            .map_or(ScriptFamily::Other, |(sc, _)| sc)
    };

    let mut evals: Vec<ClusterEval> = Vec::with_capacity(clusters.len());
    for (_, members) in clusters {
        // Group members by `(primary_lang, orientation)` and deduplicate Pass 1 vs Pass 2.
        #[derive(Clone, PartialEq, Eq, Hash)]
        struct GroupKey {
            lang: String,
            orientation: TextOrientation,
        }

        let mut by_key: HashMap<GroupKey, Vec<usize>> = HashMap::new();
        let mut bbox = [1.0_f32, 1.0, 0.0, 0.0];
        for &idx in &members {
            let r = flat[idx].word.norm_rect;
            bbox[0] = bbox[0].min(r[0]);
            bbox[1] = bbox[1].min(r[1]);
            bbox[2] = bbox[2].max(r[2]);
            bbox[3] = bbox[3].max(r[3]);
            let key = GroupKey {
                lang: flat[idx].lang_tag.clone(),
                orientation: flat[idx].orientation,
            };
            by_key.entry(key).or_default().push(idx);
        }

        let mut candidates: Vec<CandidateGroup> = Vec::with_capacity(by_key.len());
        for (key, idxs) in by_key {
            let mut sorted = idxs;
            sorted.sort_by_key(|&i| (flat[i].pass_bit, flat[i].line_idx, flat[i].word_idx));

            let mut selected: Vec<usize> = Vec::new();
            let mut pass_agree_bonus = 0.0_f32;
            for &cand_i in &sorted {
                if let Some(prev_pos) = selected
                    .iter()
                    .position(|&si| words_overlap_same_spot(flat[si].word.norm_rect, flat[cand_i].word.norm_rect))
                {
                    let prev_i = selected[prev_pos];
                    if flat[prev_i].word.text.trim().to_lowercase()
                        == flat[cand_i].word.text.trim().to_lowercase()
                    {
                        pass_agree_bonus = 0.35;
                    }
                    if flat[cand_i].word_score > flat[prev_i].word_score + 0.05 {
                        selected[prev_pos] = cand_i;
                    }
                } else {
                    selected.push(cand_i);
                }
            }

            if selected.is_empty() {
                continue;
            }
            selected.sort_by_key(|&i| (flat[i].line_idx, flat[i].word_idx));

            let mean_score =
                selected.iter().map(|&i| flat[i].word_score).sum::<f32>() / selected.len() as f32;
            let joined_lower = selected
                .iter()
                .map(|&i| flat[i].word.text.trim().to_lowercase())
                .collect::<Vec<_>>()
                .join(" ");
            let alpha_len: usize = selected
                .iter()
                .map(|&i| flat[i].word.text.chars().filter(|c| c.is_alphanumeric()).count())
                .sum();
            let single_token_bonus = if selected.len() == 1 && alpha_len >= 3 {
                0.25
            } else {
                0.0
            };
            let upright_prior = if key.orientation == TextOrientation::Deg0 {
                0.90
            } else {
                0.0
            };
            let dom_script = dominant_script_of_words(&selected);

            candidates.push(CandidateGroup {
                orientation: key.orientation,
                dom_script,
                chosen_indices: selected,
                total_score: mean_score + pass_agree_bonus + single_token_bonus + upright_prior,
                mean_score,
                alpha_len,
                joined_lower,
            });
        }

        if candidates.is_empty() {
            continue;
        }

        // Cross-engine consensus bonus when two distinct engines produce identical text
        let mut text_counts: HashMap<String, usize> = HashMap::new();
        for c in &candidates {
            *text_counts.entry(c.joined_lower.clone()).or_insert(0) += 1;
        }
        for c in &mut candidates {
            if text_counts.get(&c.joined_lower).copied().unwrap_or(0) >= 2 {
                c.total_score += 0.40;
            }
        }

        candidates.sort_by(|a, b| b.total_score.total_cmp(&a.total_score));
        evals.push(ClusterEval { bbox, candidates });
    }

    // Identify unambiguous upright anchors per cluster for row-context script tie-breaking
    let anchors: Vec<Option<ScriptFamily>> = evals
        .iter()
        .map(|ev| {
            let c0 = &ev.candidates[0];
            if c0.orientation != TextOrientation::Deg0 || c0.dom_script == ScriptFamily::Other {
                return None;
            }
            let unambiguous = ev.candidates.len() == 1
                || (c0.total_score - ev.candidates[1].total_score >= 0.85)
                || (c0.mean_score >= 1.5 && ev.candidates[1].dom_script == c0.dom_script);
            unambiguous.then_some(c0.dom_script)
        })
        .collect();

    let mut kept_entries: Vec<usize> = Vec::new();
    for (ci, ev) in evals.iter().enumerate() {
        let mut candidates_scores: Vec<f32> = ev.candidates.iter().map(|c| c.total_score).collect();

        // Row-context script tie-breaker when top-2 upright candidates have different scripts & close scores
        if ev.candidates.len() >= 2
            && ev.candidates[0].orientation == TextOrientation::Deg0
            && ev.candidates[1].orientation == TextOrientation::Deg0
            && ev.candidates[0].dom_script != ev.candidates[1].dom_script
            && (ev.candidates[0].total_score - ev.candidates[1].total_score) < 0.75
        {
            let h_c = (ev.bbox[3] - ev.bbox[1]).max(1e-4);
            let mut neighbor_scripts: HashMap<ScriptFamily, usize> = HashMap::new();
            for (ni, n_ev) in evals.iter().enumerate() {
                if ni == ci {
                    continue;
                }
                let Some(n_script) = anchors[ni] else {
                    continue;
                };
                let h_n = (n_ev.bbox[3] - n_ev.bbox[1]).max(1e-4);
                let min_h = h_c.min(h_n);
                let y_ov = (ev.bbox[3].min(n_ev.bbox[3]) - ev.bbox[1].max(n_ev.bbox[1])).max(0.0);
                let dx = (ev.bbox[0].max(n_ev.bbox[0]) - ev.bbox[2].min(n_ev.bbox[2])).max(0.0);
                if y_ov >= 0.40 * min_h && dx <= (5.5 * min_h).max(0.14) {
                    *neighbor_scripts.entry(n_script).or_insert(0) += 1;
                }
            }
            if let Some((&maj_script, &maj_cnt)) =
                neighbor_scripts.iter().max_by_key(|(_, cnt)| *cnt)
            {
                let runner_cnt = neighbor_scripts
                    .iter()
                    .filter(|&(&s, _)| s != maj_script)
                    .map(|(_, &c)| c)
                    .max()
                    .unwrap_or(0);
                if maj_cnt > runner_cnt {
                    for (k, c) in ev.candidates.iter().enumerate() {
                        if c.orientation == TextOrientation::Deg0 && c.dom_script == maj_script {
                            candidates_scores[k] += 0.55;
                        }
                    }
                }
            }
        }

        let best_idx = (0..ev.candidates.len())
            .max_by(|&a, &b| candidates_scores[a].total_cmp(&candidates_scores[b]))
            .unwrap();
        let best = &ev.candidates[best_idx];

        // Enforce rotated quality floor so rotated gibberish on upright text is always suppressed
        if best.orientation != TextOrientation::Deg0 && (best.mean_score < 1.8 || best.alpha_len < 2) {
            if let Some(deg0_cand) = ev
                .candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| c.orientation == TextOrientation::Deg0 && c.mean_score >= -0.5)
                .max_by(|&(ia, _), &(ib, _)| candidates_scores[ia].total_cmp(&candidates_scores[ib]))
                .map(|(_, c)| c)
            {
                kept_entries.extend(&deg0_cand.chosen_indices);
            }
            continue;
        }

        kept_entries.extend(&best.chosen_indices);
    }

    // Reassemble winning words across engines into spatially coherent lines per orientation.
    // This splices words won by different language engines (e.g. EN + UK/RU on the same row)
    // back into exact reading order without losing column/gap boundaries.
    let mut out = Vec::new();
    for orient in [
        TextOrientation::Deg0,
        TextOrientation::Deg180,
        TextOrientation::Deg90,
        TextOrientation::Deg270,
    ] {
        let mut words: Vec<NormalizedWord> = kept_entries
            .iter()
            .copied()
            .filter(|&i| flat[i].orientation == orient)
            .map(|i| flat[i].word.clone())
            .collect();
        if words.is_empty() {
            continue;
        }

        let is_horiz = matches!(orient, TextOrientation::Deg0 | TextOrientation::Deg180);
        // Sort perpendicular to reading axis first so band bucketing is deterministic
        words.sort_by(|a, b| {
            let ca = if is_horiz {
                (a.norm_rect[1] + a.norm_rect[3]) * 0.5
            } else {
                (a.norm_rect[0] + a.norm_rect[2]) * 0.5
            };
            let cb = if is_horiz {
                (b.norm_rect[1] + b.norm_rect[3]) * 0.5
            } else {
                (b.norm_rect[0] + b.norm_rect[2]) * 0.5
            };
            ca.total_cmp(&cb)
        });

        struct Band {
            center: f32,
            thick: f32,
            lo: f32,
            hi: f32,
            words: Vec<NormalizedWord>,
        }
        let mut bands: Vec<Band> = Vec::new();
        for w in words {
            let (lo, hi) = if is_horiz {
                (w.norm_rect[1], w.norm_rect[3])
            } else {
                (w.norm_rect[0], w.norm_rect[2])
            };
            let thick = (hi - lo).max(1e-4);
            let center = (lo + hi) * 0.5;
            let mut best: Option<(usize, f32)> = None;
            for (bi, b) in bands.iter().enumerate() {
                let min_t = thick.min(b.thick);
                let max_t = thick.max(b.thick);
                let ov = (hi.min(b.hi) - lo.max(b.lo)).max(0.0);
                let dc = (center - b.center).abs();
                if max_t <= min_t * 2.2
                    && (ov >= 0.45 * min_t || dc <= 0.45 * min_t)
                    && best.is_none_or(|(_, bd)| dc < bd)
                {
                    best = Some((bi, dc));
                }
            }
            if let Some((bi, _)) = best {
                let b = &mut bands[bi];
                let n = b.words.len() as f32;
                b.center = (b.center * n + center) / (n + 1.0);
                b.thick = (b.thick * n + thick) / (n + 1.0);
                b.lo = b.lo.min(lo);
                b.hi = b.hi.max(hi);
                b.words.push(w);
            } else {
                bands.push(Band {
                    center,
                    thick,
                    lo,
                    hi,
                    words: vec![w],
                });
            }
        }

        bands.sort_by(|a, b| a.center.total_cmp(&b.center));
        for mut band in bands {
            match orient {
                TextOrientation::Deg0 => {
                    band.words
                        .sort_by(|a, b| a.norm_rect[0].total_cmp(&b.norm_rect[0]));
                }
                TextOrientation::Deg180 => {
                    band.words
                        .sort_by(|a, b| b.norm_rect[2].total_cmp(&a.norm_rect[2]));
                }
                TextOrientation::Deg90 => {
                    band.words
                        .sort_by(|a, b| a.norm_rect[1].total_cmp(&b.norm_rect[1]));
                }
                TextOrientation::Deg270 => {
                    band.words
                        .sort_by(|a, b| b.norm_rect[3].total_cmp(&a.norm_rect[3]));
                }
            }

            let mut cur_line: Vec<NormalizedWord> = Vec::new();
            for w in band.words {
                let split_here = if let Some(prev) = cur_line.last() {
                    let (t, gap) = if is_horiz {
                        let min_h = (prev.norm_rect[3] - prev.norm_rect[1])
                            .min(w.norm_rect[3] - w.norm_rect[1])
                            .max(1e-4);
                        let g = (w.norm_rect[0].max(prev.norm_rect[0])
                            - w.norm_rect[2].min(prev.norm_rect[2]))
                        .max(0.0);
                        (min_h, g)
                    } else {
                        let min_w = (prev.norm_rect[2] - prev.norm_rect[0])
                            .min(w.norm_rect[2] - w.norm_rect[0])
                            .max(1e-4);
                        let g = (w.norm_rect[1].max(prev.norm_rect[1])
                            - w.norm_rect[3].min(prev.norm_rect[3]))
                        .max(0.0);
                        (min_w, g)
                    };
                    gap > t * 2.5
                } else {
                    false
                };

                if split_here && !cur_line.is_empty() {
                    out.push(build_norm_line(std::mem::take(&mut cur_line), orient));
                }
                cur_line.push(w);
            }
            if !cur_line.is_empty() {
                out.push(build_norm_line(cur_line, orient));
            }
        }
    }

    out
}

fn build_norm_line(words: Vec<NormalizedWord>, orientation: TextOrientation) -> NormalizedLine {
    let text = words
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let mut min_x = 1.0_f32;
    let mut min_y = 1.0_f32;
    let mut max_x = 0.0_f32;
    let mut max_y = 0.0_f32;
    for w in &words {
        min_x = min_x.min(w.norm_rect[0]);
        min_y = min_y.min(w.norm_rect[1]);
        max_x = max_x.max(w.norm_rect[2]);
        max_y = max_y.max(w.norm_rect[3]);
    }
    NormalizedLine {
        text,
        norm_rect: [min_x, min_y, max_x.max(min_x), max_y.max(min_y)],
        words,
        orientation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_word(text: &str, r: [f32; 4]) -> NormalizedWord {
        NormalizedWord {
            text: text.to_string(),
            norm_rect: r,
            confidence: 0.85,
            cand_margin: 0.7,
            pass_mask: 0b1,
            pass_exact_agree: false,
        }
    }

    fn mk_line(words: Vec<NormalizedWord>, orientation: TextOrientation) -> NormalizedLine {
        let text = words
            .iter()
            .map(|w| w.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        let mut min_x = 1.0_f32;
        let mut min_y = 1.0_f32;
        let mut max_x = 0.0_f32;
        let mut max_y = 0.0_f32;
        for w in &words {
            min_x = min_x.min(w.norm_rect[0]);
            min_y = min_y.min(w.norm_rect[1]);
            max_x = max_x.max(w.norm_rect[2]);
            max_y = max_y.max(w.norm_rect[3]);
        }
        NormalizedLine {
            text,
            norm_rect: [min_x, min_y, max_x, max_y],
            words,
            orientation,
        }
    }

    #[test]
    fn bilingual_sentence_picks_cyrillic_name_over_latin_hallucination() {
        let en_words = vec![
            mk_word("Good", [0.10, 0.40, 0.16, 0.44]),
            mk_word("to", [0.17, 0.40, 0.20, 0.44]),
            mk_word("see", [0.21, 0.40, 0.25, 0.44]),
            mk_word("you,", [0.26, 0.40, 0.31, 0.44]),
            mk_word("AeHL.1c", [0.32, 0.40, 0.41, 0.44]),
            mk_word("What's", [0.42, 0.40, 0.49, 0.44]),
            mk_word("next?", [0.50, 0.40, 0.56, 0.44]),
        ];
        let ru_words = vec![
            mk_word("Good", [0.10, 0.40, 0.16, 0.44]),
            mk_word("to", [0.17, 0.40, 0.20, 0.44]),
            mk_word("see", [0.21, 0.40, 0.25, 0.44]),
            mk_word("you,", [0.26, 0.40, 0.31, 0.44]),
            mk_word("Денис.", [0.32, 0.40, 0.41, 0.44]),
            mk_word("What's", [0.42, 0.40, 0.49, 0.44]),
            mk_word("next?", [0.50, 0.40, 0.56, 0.44]),
        ];

        let merged = merge_engine_results(
            vec![
                EngineRun {
                    lang_tag: "en-US".into(),
                    orientation: TextOrientation::Deg0,
                    pass_bit: 0b1,
                    lines: vec![mk_line(en_words, TextOrientation::Deg0)],
                },
                EngineRun {
                    lang_tag: "ru".into(),
                    orientation: TextOrientation::Deg0,
                    pass_bit: 0b1,
                    lines: vec![mk_line(ru_words, TextOrientation::Deg0)],
                },
            ],
            Language::Uk,
        );
        let joined: String = merged
            .iter()
            .flat_map(|l| l.words.iter().map(|w| w.text.as_str()))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(joined, "Good to see you, Денис. What's next?");
    }

    #[test]
    fn trilingual_merge_and_two_to_one_split_resolution() {
        // English + Ukrainian + Polish; `en-US` splits `"Денис."` into `"AeHL."` + `"1c"`.
        let en_words = vec![
            mk_word("Settings", [0.05, 0.10, 0.15, 0.14]),
            mk_word("AeHL.", [0.16, 0.10, 0.22, 0.14]),
            mk_word("1c", [0.225, 0.10, 0.26, 0.14]),
            mk_word("Zolc", [0.27, 0.10, 0.34, 0.14]),
        ];
        let uk_words = vec![
            mk_word("Sett1ngs", [0.05, 0.10, 0.15, 0.14]),
            mk_word("Денис.", [0.16, 0.10, 0.26, 0.14]),
            mk_word("20lс", [0.27, 0.10, 0.34, 0.14]),
        ];
        let pl_words = vec![
            mk_word("Settings", [0.05, 0.10, 0.15, 0.14]),
            mk_word("Aeuuc", [0.16, 0.10, 0.26, 0.14]),
            mk_word("Żółć", [0.27, 0.10, 0.34, 0.14]),
        ];

        let merged = merge_engine_results(
            vec![
                EngineRun {
                    lang_tag: "en-US".into(),
                    orientation: TextOrientation::Deg0,
                    pass_bit: 0b1,
                    lines: vec![mk_line(en_words, TextOrientation::Deg0)],
                },
                EngineRun {
                    lang_tag: "uk-UA".into(),
                    orientation: TextOrientation::Deg0,
                    pass_bit: 0b1,
                    lines: vec![mk_line(uk_words, TextOrientation::Deg0)],
                },
                EngineRun {
                    lang_tag: "pl-PL".into(),
                    orientation: TextOrientation::Deg0,
                    pass_bit: 0b1,
                    lines: vec![mk_line(pl_words, TextOrientation::Deg0)],
                },
            ],
            Language::Uk,
        );
        let words: Vec<&str> = merged
            .iter()
            .flat_map(|l| l.words.iter().map(|w| w.text.as_str()))
            .collect();
        assert_eq!(words, vec!["Settings", "Денис.", "Żółć"]);
    }

    #[test]
    fn rotation_and_unrotate_round_trip() {
        // 4x2 grayscale buffer with a single white marker at (x=3, y=0)
        let w = 4usize;
        let h = 2usize;
        let mut src = vec![0u8; w * h];
        src[3] = 255;

        for orient in [
            TextOrientation::Deg0,
            TextOrientation::Deg90,
            TextOrientation::Deg180,
            TextOrientation::Deg270,
        ] {
            let (rw, rh, rot) = rotate_gray_buf(&src, w, h, orient);
            let mut found = None;
            for py in 0..rh as usize {
                for px in 0..rw as usize {
                    if rot[py * rw as usize + px] == 255 {
                        found = Some([
                            px as f32 / rw as f32,
                            py as f32 / rh as f32,
                            (px + 1) as f32 / rw as f32,
                            (py + 1) as f32 / rh as f32,
                        ]);
                    }
                }
            }
            let norm = found.expect("marker pixel missing after rotation");
            let unrot = unrotate_norm_rect(norm, orient);
            assert!((unrot[0] - 0.75).abs() < 1e-4, "{orient:?}: {unrot:?}");
            assert!((unrot[1] - 0.00).abs() < 1e-4, "{orient:?}: {unrot:?}");
            assert!((unrot[2] - 1.00).abs() < 1e-4, "{orient:?}: {unrot:?}");
            assert!((unrot[3] - 0.50).abs() < 1e-4, "{orient:?}: {unrot:?}");
        }
    }

    #[test]
    fn upside_down_clean_word_beats_upright_gibberish_and_vice_versa() {
        let merged = merge_engine_results(
            vec![
                EngineRun {
                    lang_tag: "en-US".into(),
                    orientation: TextOrientation::Deg0,
                    pass_bit: 0b1,
                    lines: vec![mk_line(
                        vec![
                            mk_word("3xN.1p", [0.20, 0.20, 0.35, 0.25]),
                            mk_word("Hello", [0.20, 0.40, 0.35, 0.45]),
                        ],
                        TextOrientation::Deg0,
                    )],
                },
                EngineRun {
                    lang_tag: "en-US".into(),
                    orientation: TextOrientation::Deg180,
                    pass_bit: 0b1,
                    lines: vec![mk_line(
                        vec![
                            mk_word("World", [0.20, 0.20, 0.35, 0.25]),
                            mk_word("oll3H", [0.20, 0.40, 0.35, 0.45]),
                        ],
                        TextOrientation::Deg180,
                    )],
                },
            ],
            Language::En,
        );
        let words: Vec<(&str, TextOrientation)> = merged
            .iter()
            .flat_map(|l| l.words.iter().map(move |w| (w.text.as_str(), l.orientation)))
            .collect();
        assert!(words.contains(&("World", TextOrientation::Deg180)));
        assert!(words.contains(&("Hello", TextOrientation::Deg0)));
    }

    #[test]
    fn bilingual_homoglyph_you_vs_cyrillic_and_name() {
        let en_words = vec![
            mk_word("Good", [0.10, 0.40, 0.16, 0.44]),
            mk_word("to", [0.17, 0.40, 0.20, 0.44]),
            mk_word("see", [0.21, 0.40, 0.25, 0.44]),
            mk_word("you,", [0.26, 0.40, 0.31, 0.44]),
            mk_word("AeHL.1c", [0.32, 0.40, 0.41, 0.44]),
            mk_word("What's", [0.42, 0.40, 0.49, 0.44]),
            mk_word("next?", [0.50, 0.40, 0.56, 0.44]),
        ];
        let ru_words = vec![
            mk_word("Good", [0.10, 0.40, 0.16, 0.44]),
            mk_word("to", [0.17, 0.40, 0.20, 0.44]),
            mk_word("see", [0.21, 0.40, 0.25, 0.44]),
            mk_word("уои,", [0.26, 0.40, 0.31, 0.44]),
            mk_word("Денис.", [0.32, 0.40, 0.41, 0.44]),
            mk_word("What's", [0.42, 0.40, 0.49, 0.44]),
            mk_word("next?", [0.50, 0.40, 0.56, 0.44]),
        ];

        let merged = merge_engine_results(
            vec![
                EngineRun {
                    lang_tag: "en-US".into(),
                    orientation: TextOrientation::Deg0,
                    pass_bit: 0b1,
                    lines: vec![mk_line(en_words, TextOrientation::Deg0)],
                },
                EngineRun {
                    lang_tag: "ru".into(),
                    orientation: TextOrientation::Deg0,
                    pass_bit: 0b1,
                    lines: vec![mk_line(ru_words, TextOrientation::Deg0)],
                },
            ],
            Language::Uk,
        );
        let joined: String = merged
            .iter()
            .flat_map(|l| l.words.iter().map(|w| w.text.as_str()))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(joined, "Good to see you, Денис. What's next?");
    }

    #[test]
    #[ignore = "Manual real-screenshot OCR verification via SHOTCRAFT_VERIFY_OCR_IMG"]
    fn verify_real_screenshot_all_orientations() {
        let path = std::env::var("SHOTCRAFT_VERIFY_OCR_IMG")
            .expect("Set SHOTCRAFT_VERIFY_OCR_IMG to an image path");
        let base = image::open(&path)
            .expect("Failed to open verification image")
            .to_rgba8();
        for (label, img, expected_orient) in [
            ("0deg", base.clone(), TextOrientation::Deg0),
            ("180deg", image::imageops::rotate180(&base), TextOrientation::Deg180),
            ("90deg", image::imageops::rotate90(&base), TextOrientation::Deg90),
            ("270deg", image::imageops::rotate270(&base), TextOrientation::Deg270),
        ] {
            let t0 = std::time::Instant::now();
            let r = egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::Vec2::new(img.width() as f32, img.height() as f32),
            );
            let lines = crate::ocr::recognize_text_in_region(&img, r, Language::Uk, &[])
                .expect("OCR failed");
            let dt = t0.elapsed();
            let full_text: Vec<String> = lines
                .iter()
                .map(|l| {
                    format!(
                        "[{:?}] {}",
                        l.orientation,
                        l.words
                            .iter()
                            .map(|w| w.text.as_str())
                            .collect::<Vec<_>>()
                            .join(" ")
                    )
                })
                .collect();
            println!(
                "=== {label} ({:?}, {} lines) ===\n{}",
                dt,
                lines.len(),
                full_text.join("\n")
            );
            let joined = full_text.join(" ");
            assert!(
                joined.contains("Денис"),
                "{label} failed to recognize Cyrillic 'Денис': {joined}"
            );
            let expected_tag = format!("[{expected_orient:?}]");
            assert!(
                full_text
                    .iter()
                    .any(|line| line.starts_with(&expected_tag) && line.contains("Денис")),
                "{label} did not tag headline with {expected_tag}: {joined}"
            );
            if label == "0deg" {
                assert!(
                    joined.contains("Денис, what should we build today?"),
                    "0deg headline mismatch: {joined}"
                );
                let spurious_rot: Vec<&String> = full_text
                    .iter()
                    .filter(|l| !l.starts_with("[Deg0]"))
                    .collect();
                assert!(
                    spurious_rot.is_empty(),
                    "0deg emitted spurious rotated lines: {spurious_rot:?}"
                );
            }
        }
    }
}
