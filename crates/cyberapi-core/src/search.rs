//! Keyword matching with pinyin (F15.1): `yhgl`, `yonghu` and `用户` all find
//! "用户管理".

use crate::model::{ApiStatus, HttpMethod};
use pinyin::ToPinyinMulti;
use std::cell::RefCell;
use std::ops::Range;

/// Structured filter criteria for the API tree and search views.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ApiFilter {
    pub status: Option<ApiStatus>,
    pub tag: Option<String>,
}

impl ApiFilter {
    pub fn is_empty(&self) -> bool {
        self.status.is_none() && self.tag.as_ref().is_none_or(|t| clean_tag(t).is_empty())
    }
}

/// Parsed tree/palette search query supporting plain text/pinyin/method/path,
/// `#tag` tokens, and `@developing` / `@released` / `@deprecated` status tokens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery {
    text: String,
    statuses: Vec<ApiStatus>,
    tags: Vec<String>,
}

impl SearchQuery {
    pub fn parse(raw: &str, filter: &ApiFilter) -> Self {
        let mut text_tokens = Vec::new();
        let mut statuses = Vec::new();
        let mut tags = Vec::new();

        if let Some(status) = filter.status {
            push_unique_status(&mut statuses, status);
        }
        if let Some(tag) = &filter.tag {
            let cleaned = clean_tag(tag);
            if !cleaned.is_empty() {
                push_unique_tag(&mut tags, cleaned);
            }
        }

        for token in raw.split_whitespace() {
            if let Some(status) = parse_status_token(token) {
                push_unique_status(&mut statuses, status);
                continue;
            }
            if let Some(rest) = token.strip_prefix('#') {
                let cleaned = rest.trim();
                if !cleaned.is_empty() {
                    push_unique_tag(&mut tags, cleaned);
                    continue;
                }
            }
            text_tokens.push(token);
        }

        Self {
            text: text_tokens.join(" ").to_lowercase(),
            statuses,
            tags,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.statuses.is_empty() && self.tags.is_empty()
    }

    pub fn has_constraints(&self) -> bool {
        !self.statuses.is_empty() || !self.tags.is_empty()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn statuses(&self) -> &[ApiStatus] {
        &self.statuses
    }

    pub fn tags(&self) -> &[String] {
        &self.tags
    }

    pub fn matches_constraints(&self, status: ApiStatus, tags: &[String]) -> bool {
        if !self.statuses.iter().all(|wanted| *wanted == status) {
            return false;
        }
        self.tags
            .iter()
            .all(|wanted| tags.iter().any(|candidate| eq_ignore_case(candidate, wanted)))
    }

    pub fn matches_api(&self, name: &str, method: HttpMethod, path: &str, status: ApiStatus, tags: &[String]) -> bool {
        if !self.matches_constraints(status, tags) {
            return false;
        }
        self.text.is_empty()
            || method.as_str().eq_ignore_ascii_case(&self.text)
            || contains_lower_needle(path, &self.text)
            || matches_text_or_pinyin(name, &self.text)
    }
}

fn clean_tag(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed.strip_prefix('#').unwrap_or(trimmed).trim()
}

fn parse_status_token(token: &str) -> Option<ApiStatus> {
    match token.to_ascii_lowercase().as_str() {
        "@developing" => Some(ApiStatus::Developing),
        "@released" => Some(ApiStatus::Released),
        "@deprecated" => Some(ApiStatus::Deprecated),
        _ => None,
    }
}

fn push_unique_status(list: &mut Vec<ApiStatus>, status: ApiStatus) {
    if !list.contains(&status) {
        list.push(status);
    }
}

fn push_unique_tag(list: &mut Vec<String>, tag: &str) {
    if !list.iter().any(|existing| eq_ignore_case(existing, tag)) {
        list.push(tag.to_owned());
    }
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

/// Whether `keyword` occurs in `content`, ignoring case, or in its pinyin:
/// either the full spelling (`yonghuguanli`) or the initials (`yhgl`).
///
/// Every reading of a heteronym counts. The old app spelled out every
/// combination of readings — their product, which explodes on a long name
/// (#23) — and then searched all of them glued into one string, so a keyword
/// could match across two combinations. This walks the characters instead,
/// trying each reading only where the keyword still fits.
pub fn matches_text_or_pinyin(content: &str, keyword: &str) -> bool {
    keyword.is_empty() || match_range(content, keyword).is_some()
}

/// Case-insensitive substring check matching `haystack.to_lowercase().contains(lower_needle)`
/// without allocating on ASCII inputs (assuming `lower_needle` is already lowercase).
pub(crate) fn contains_lower_needle(haystack: &str, lower_needle: &str) -> bool {
    if lower_needle.is_empty() {
        return true;
    }
    if haystack.is_ascii() && lower_needle.is_ascii() {
        let h = haystack.as_bytes();
        let n = lower_needle.as_bytes();
        return h.len() >= n.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n));
    }
    with_scratch(|scratch| {
        lowercase_into(haystack, &mut scratch.content_lower);
        scratch.content_lower.contains(lower_needle)
    })
}

/// Where [`matches_text_or_pinyin`] found `keyword` in `content`, counted in
/// characters: the first place, by text before pinyin, the initials before
/// the spelling. What a list marks in the name. `None` for no keyword.
pub fn match_range(content: &str, keyword: &str) -> Option<Range<usize>> {
    if keyword.is_empty() {
        return None;
    }
    if content.is_ascii() && keyword.is_ascii() {
        let hay = content.as_bytes();
        let needle = keyword.as_bytes();
        if needle.len() > hay.len() {
            return None;
        }
        return hay
            .windows(needle.len())
            .position(|window| window.eq_ignore_ascii_case(needle))
            .map(|start| start..start + needle.len());
    }
    match_range_unicode(content, keyword)
}

fn is_already_lowercase(s: &str) -> bool {
    s.chars().all(|c| {
        if c.is_ascii() {
            !c.is_ascii_uppercase()
        } else {
            let mut lower = c.to_lowercase();
            lower.next() == Some(c) && lower.next().is_none()
        }
    })
}

fn lowercase_into<'a>(text: &'a str, buf: &'a mut String) -> &'a str {
    if is_already_lowercase(text) {
        return text;
    }
    buf.clear();
    for ch in text.chars() {
        for lc in ch.to_lowercase() {
            buf.push(lc);
        }
    }
    buf.as_str()
}

fn match_range_unicode(content: &str, keyword: &str) -> Option<Range<usize>> {
    let kw_owned;
    let kw: &str = if is_already_lowercase(keyword) {
        keyword
    } else {
        kw_owned = keyword.to_lowercase();
        &kw_owned
    };

    with_scratch(|scratch| {
        let lowered = lowercase_into(content, &mut scratch.content_lower);
        if let Some(at) = lowered.find(kw) {
            let count = content.chars().count();
            if lowered.chars().count() != count {
                return Some(0..count);
            }
            let start = lowered[..at].chars().count();
            return Some(start..start + kw.chars().count());
        }
        if content.is_ascii() {
            return None;
        }

        scratch.readings.clear();
        scratch.spans.clear();
        for ch in content.chars() {
            let start = scratch.readings.len() as u32;
            push_readings_of(ch, &mut scratch.readings);
            let end = scratch.readings.len() as u32;
            scratch.spans.push((start, end));
        }

        initials_range(&scratch.spans, &scratch.readings, kw)
            .or_else(|| spelling_range(&scratch.spans, &scratch.readings, kw, &mut scratch.failed))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    Static(&'static str),
    Inline { len: u8, buf: [u8; 12] },
}

impl Reading {
    fn from_inline(s: &str) -> Option<Self> {
        let bytes = s.as_bytes();
        if bytes.len() <= 12 {
            let mut buf = [0u8; 12];
            buf[..bytes.len()].copy_from_slice(bytes);
            Some(Self::Inline {
                len: bytes.len() as u8,
                buf,
            })
        } else {
            None
        }
    }

    fn as_str(&self) -> &str {
        match self {
            Self::Static(s) => s,
            Self::Inline { len, buf } => std::str::from_utf8(&buf[..usize::from(*len)]).unwrap_or(""),
        }
    }
}

#[derive(Default)]
struct SearchScratch {
    content_lower: String,
    readings: Vec<Reading>,
    spans: Vec<(u32, u32)>,
    failed: Vec<bool>,
}

thread_local! {
    static SEARCH_SCRATCH: RefCell<SearchScratch> = RefCell::new(SearchScratch::default());
}

fn with_scratch<R>(f: impl FnOnce(&mut SearchScratch) -> R) -> R {
    SEARCH_SCRATCH.with(|cell| {
        if let Ok(mut guard) = cell.try_borrow_mut() {
            f(&mut guard)
        } else {
            let mut local = SearchScratch::default();
            f(&mut local)
        }
    })
}

fn push_unique(pool: &mut Vec<Reading>, span_start: usize, candidate: Reading) {
    if !pool[span_start..]
        .iter()
        .any(|existing| existing.as_str() == candidate.as_str())
    {
        pool.push(candidate);
    }
}

fn push_umlaut_replaced(pool: &mut Vec<Reading>, span_start: usize, plain: &str, with: &str) {
    let mut buf = [0u8; 12];
    let mut len = 0usize;
    let mut rest = plain;
    while let Some(pos) = rest.find('ü') {
        let prefix = &rest[..pos];
        let needed = len + prefix.len() + with.len();
        if needed > buf.len() {
            return;
        }
        buf[len..len + prefix.len()].copy_from_slice(prefix.as_bytes());
        len += prefix.len();
        buf[len..len + with.len()].copy_from_slice(with.as_bytes());
        len += with.len();
        rest = &rest[pos + 'ü'.len_utf8()..];
    }
    if len + rest.len() > buf.len() {
        return;
    }
    buf[len..len + rest.len()].copy_from_slice(rest.as_bytes());
    len += rest.len();
    push_unique(pool, span_start, Reading::Inline { len: len as u8, buf });
}

fn push_readings_of(ch: char, pool: &mut Vec<Reading>) {
    let span_start = pool.len();
    let Some(multi) = ch.to_pinyin_multi() else {
        let mut buf = [0u8; 12];
        let mut len = 0usize;
        for lc in ch.to_lowercase() {
            let mut tmp = [0u8; 4];
            let encoded = lc.encode_utf8(&mut tmp);
            if len + encoded.len() <= buf.len() {
                buf[len..len + encoded.len()].copy_from_slice(encoded.as_bytes());
                len += encoded.len();
            }
        }
        pool.push(Reading::Inline { len: len as u8, buf });
        return;
    };
    for pinyin in multi {
        let plain = pinyin.plain();
        if plain.contains('ü') {
            push_umlaut_replaced(pool, span_start, plain, "v");
            push_umlaut_replaced(pool, span_start, plain, "u");
        }
        let item = Reading::Static(plain);
        if Reading::from_inline(plain).is_some() || !plain.is_empty() {
            push_unique(pool, span_start, item);
        }
    }
}

fn span_readings(readings: &[Reading], span: (u32, u32)) -> &[Reading] {
    &readings[span.0 as usize..span.1 as usize]
}

fn initials_range(spans: &[(u32, u32)], readings: &[Reading], keyword: &str) -> Option<Range<usize>> {
    let mut stack_wanted = ['\0'; 32];
    let mut heap_wanted = Vec::new();
    let mut count = 0usize;
    for ch in keyword.chars() {
        if count < stack_wanted.len() {
            stack_wanted[count] = ch;
        } else {
            if heap_wanted.is_empty() {
                heap_wanted.extend_from_slice(&stack_wanted);
            }
            heap_wanted.push(ch);
        }
        count += 1;
    }
    let wanted: &[char] = if heap_wanted.is_empty() {
        &stack_wanted[..count]
    } else {
        &heap_wanted
    };
    if wanted.len() > spans.len() {
        return None;
    }
    (0..=spans.len() - wanted.len())
        .find(|&start| {
            wanted.iter().enumerate().all(|(offset, &letter)| {
                span_readings(readings, spans[start + offset])
                    .iter()
                    .any(|reading| reading.as_str().starts_with(letter))
            })
        })
        .map(|start| start..start + wanted.len())
}

fn spelling_range(
    spans: &[(u32, u32)],
    readings: &[Reading],
    keyword: &str,
    failed_scratch: &mut Vec<bool>,
) -> Option<Range<usize>> {
    if spans.len() <= 64 && keyword.len() < 128 {
        let mut failed_masks = [0u128; 65];
        for (at, &span) in spans.iter().enumerate() {
            for reading in span_readings(readings, span) {
                let r = reading.as_str();
                for (offset, _) in r.char_indices() {
                    let tail = &r[offset..];
                    if tail.starts_with(keyword) {
                        return Some(at..at + 1);
                    }
                    if keyword.starts_with(tail)
                        && let Some(end) =
                            continues_bits(spans, readings, keyword, at + 1, tail.len(), &mut failed_masks)
                    {
                        return Some(at..end);
                    }
                }
            }
        }
        return None;
    }

    let stride = keyword.len() + 1;
    let total = (spans.len() + 1) * stride;
    failed_scratch.clear();
    failed_scratch.resize(total, false);
    for (at, &span) in spans.iter().enumerate() {
        for reading in span_readings(readings, span) {
            let r = reading.as_str();
            for (offset, _) in r.char_indices() {
                let tail = &r[offset..];
                if tail.starts_with(keyword) {
                    return Some(at..at + 1);
                }
                if keyword.starts_with(tail)
                    && let Some(end) =
                        continues_flat(spans, readings, keyword, at + 1, tail.len(), stride, failed_scratch)
                {
                    return Some(at..end);
                }
            }
        }
    }
    None
}

fn continues_bits(
    spans: &[(u32, u32)],
    readings: &[Reading],
    keyword: &str,
    at: usize,
    used: usize,
    failed: &mut [u128; 65],
) -> Option<usize> {
    let rest = &keyword[used..];
    if rest.is_empty() {
        return Some(at);
    }
    let bit = 1u128 << used;
    if at == spans.len() || (failed[at] & bit) != 0 {
        return None;
    }
    for reading in span_readings(readings, spans[at]) {
        let r = reading.as_str();
        if r.starts_with(rest) {
            return Some(at + 1);
        }
        if rest.starts_with(r)
            && let Some(end) = continues_bits(spans, readings, keyword, at + 1, used + r.len(), failed)
        {
            return Some(end);
        }
    }
    failed[at] |= bit;
    None
}

fn continues_flat(
    spans: &[(u32, u32)],
    readings: &[Reading],
    keyword: &str,
    at: usize,
    used: usize,
    stride: usize,
    failed: &mut [bool],
) -> Option<usize> {
    let rest = &keyword[used..];
    if rest.is_empty() {
        return Some(at);
    }
    let idx = at * stride + used;
    if at == spans.len() || failed[idx] {
        return None;
    }
    for reading in span_readings(readings, spans[at]) {
        let r = reading.as_str();
        if r.starts_with(rest) {
            return Some(at + 1);
        }
        if rest.starts_with(r)
            && let Some(end) = continues_flat(spans, readings, keyword, at + 1, used + r.len(), stride, failed)
        {
            return Some(end);
        }
    }
    failed[idx] = true;
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_found_is_marked_in_characters() {
        assert_eq!(match_range("User API", "api"), Some(5..8));
        assert_eq!(match_range("获取token", "TOKEN"), Some(2..7));
        assert_eq!(match_range("用户管理", "yhgl"), Some(0..4));
        assert_eq!(match_range("用户管理", "guan"), Some(2..3));
        assert_eq!(match_range("用户管理", "huguan"), Some(1..3));
        assert_eq!(match_range("用户管理", "nghug"), Some(0..3));
        assert_eq!(match_range("用户管理", "order"), None);
        assert_eq!(match_range("anything", ""), None);
    }

    #[test]
    fn plain_text_ignores_case() {
        assert!(matches_text_or_pinyin("User API", "api"));
        assert!(matches_text_or_pinyin("User API", "USER"));
        assert!(!matches_text_or_pinyin("User API", "order"));
        assert!(matches_text_or_pinyin("anything", ""));
    }

    #[test]
    fn full_spelling_and_initials() {
        assert!(matches_text_or_pinyin("用户管理", "yonghu"));
        assert!(matches_text_or_pinyin("用户管理", "yonghuguanli"));
        assert!(matches_text_or_pinyin("用户管理", "huguan"));
        assert!(matches_text_or_pinyin("用户管理", "yhgl"));
        assert!(matches_text_or_pinyin("用户管理", "hg"));
        assert!(!matches_text_or_pinyin("用户管理", "guanyong"));
        assert!(!matches_text_or_pinyin("用户管理", "yg"));
    }

    #[test]
    fn a_match_may_start_and_end_inside_a_syllable() {
        assert!(matches_text_or_pinyin("用户管理", "nghug"));
        assert!(matches_text_or_pinyin("用户", "ongh"));
    }

    #[test]
    fn mixed_text_spells_through() {
        assert!(matches_text_or_pinyin("获取token", "huoqutoken"));
        assert!(matches_text_or_pinyin("获取token", "hqtoken"));
        assert!(matches_text_or_pinyin("v1用户", "v1yh"));
    }

    #[test]
    fn every_reading_of_a_heteronym_counts() {
        // 行: xing / hang
        assert!(matches_text_or_pinyin("银行", "yinhang"));
        assert!(matches_text_or_pinyin("行为", "xingwei"));
        assert!(matches_text_or_pinyin("银行", "yh"));
        assert!(matches_text_or_pinyin("银行", "yx"));
    }

    #[test]
    fn u_umlaut_is_typed_as_v_or_u() {
        assert!(matches_text_or_pinyin("绿色", "lvse"));
        assert!(matches_text_or_pinyin("绿色", "luse"));
    }

    #[test]
    fn readings_do_not_join_across_combinations() {
        // The old matcher glued every combination into one string, so the
        // end of one and the start of the next could match together.
        assert!(!matches_text_or_pinyin("行行", "hangxinghang"));
    }

    #[test]
    fn a_long_name_stays_cheap() {
        // 30 heteronyms: the old approach would spell out 2^30 combinations.
        let name = "行".repeat(30);
        assert!(!matches_text_or_pinyin(&name, "hangxingz"));
        assert!(matches_text_or_pinyin(&name, "hangxinghang"));
    }

    #[test]
    fn search_query_parses_tag_and_status_tokens_and_filters() {
        let q = SearchQuery::parse("login #Auth @deprecated", &ApiFilter::default());
        assert_eq!(q.text(), "login");
        assert_eq!(q.statuses(), &[ApiStatus::Deprecated]);
        assert_eq!(q.tags(), &["Auth"]);
        assert!(q.matches_api(
            "User Login",
            HttpMethod::Post,
            "/login",
            ApiStatus::Deprecated,
            &["auth".into(), "v1".into()],
        ));
        assert!(!q.matches_api(
            "User Login",
            HttpMethod::Post,
            "/login",
            ApiStatus::Released,
            &["auth".into()],
        ));
        assert!(!q.matches_api(
            "User Login",
            HttpMethod::Post,
            "/login",
            ApiStatus::Deprecated,
            &["v1".into()],
        ));

        let structured = SearchQuery::parse(
            "",
            &ApiFilter {
                status: Some(ApiStatus::Developing),
                tag: Some("#Payments".into()),
            },
        );
        assert!(structured.has_constraints());
        assert!(structured.matches_api(
            "Charge",
            HttpMethod::Post,
            "/pay",
            ApiStatus::Developing,
            &["payments".into()],
        ));

        // Plain emails or unknown @handles remain plain text tokens.
        let email = SearchQuery::parse("user@example.com #", &ApiFilter::default());
        assert!(!email.has_constraints());
        assert_eq!(email.text(), "user@example.com #");
    }
}
