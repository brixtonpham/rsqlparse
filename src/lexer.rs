//! Pure-Rust O(n) deterministic state-machine SQL lexer.
//!
//! Matches `sqlparse.lexer` token-for-token with zero regex backtracking and
//! linear worst-case complexity across all adversarial inputs.

use std::collections::HashMap;

use crate::keywords::lookup_keyword;
use crate::tokens::TokenKind;

/// A zero-copy token slice produced by the lexer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LexToken<'a> {
    pub kind: TokenKind,
    pub value: &'a str,
}

#[inline]
fn is_sql_letter(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || ('\u{00C0}'..='\u{00DC}').contains(&ch)
        || ('\u{00E0}'..='\u{00FC}').contains(&ch)
}

#[inline]
fn is_sql_letter_or_underscore(ch: char) -> bool {
    ch == '_' || is_sql_letter(ch)
}

#[inline]
fn is_word_char(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

#[inline]
fn is_sql_ws(ch: char) -> bool {
    ch.is_whitespace()
        || ch == '\u{001C}'
        || ch == '\u{001D}'
        || ch == '\u{001E}'
        || ch == '\u{001F}'
}

#[inline]
fn prev_char(text: &str, pos: usize) -> Option<char> {
    if pos == 0 {
        None
    } else {
        text[..pos].chars().next_back()
    }
}

#[inline]
fn next_char(text: &str, pos: usize) -> Option<char> {
    text[pos..].chars().next()
}

#[inline]
fn is_word_boundary_after(text: &str, end: usize) -> bool {
    match next_char(text, end) {
        None => true,
        Some(ch) => !is_word_char(ch),
    }
}

/// Match an ASCII keyword case-insensitively at `pos` with no trailing word char check yet.
#[inline]
fn match_ascii_ci(bytes: &[u8], pos: usize, kw: &[u8]) -> Option<usize> {
    let end = pos + kw.len();
    if end > bytes.len() {
        return None;
    }
    for (a, b) in bytes[pos..end].iter().zip(kw.iter()) {
        if a.to_ascii_uppercase() != *b {
            return None;
        }
    }
    Some(end)
}

/// Match an ASCII keyword case-insensitively followed by a word boundary `\b`.
#[inline]
fn match_kw_wb(text: &str, pos: usize, kw: &[u8]) -> Option<usize> {
    let end = match_ascii_ci(text.as_bytes(), pos, kw)?;
    if is_word_boundary_after(text, end) {
        Some(end)
    } else {
        None
    }
}

/// Advance past one or more whitespace characters (`\s+`). Returns `None` if zero whitespace.
#[inline]
fn skip_ws_plus(text: &str, pos: usize) -> Option<usize> {
    let mut cur = pos;
    for ch in text[pos..].chars() {
        if is_sql_ws(ch) {
            cur += ch.len_utf8();
        } else {
            break;
        }
    }
    if cur > pos {
        Some(cur)
    } else {
        None
    }
}

/// Advance past zero or more whitespace characters (`\s*`).
#[inline]
fn skip_ws_star(text: &str, pos: usize) -> usize {
    let mut cur = pos;
    for ch in text[pos..].chars() {
        if is_sql_ws(ch) {
            cur += ch.len_utf8();
        } else {
            break;
        }
    }
    cur
}

/// Pre-indexed delimited spans for dollar-quoted literals (`$tag$...$tag$`) and
/// multiline comments (`/*...*/`, `/*+...*/`).
///
/// Mirrors `sqlparse.keywords.DelimitedSpans` in pure Rust so unclosed openers
/// resolve in O(log n) instead of O(n) per position (preventing CVE-2026-59893).
struct DelimitedSpans<'a> {
    openers: HashMap<usize, (usize, &'a str, TokenKind)>,
    closers: HashMap<&'a str, Vec<(usize, usize)>>,
}

impl<'a> DelimitedSpans<'a> {
    fn build(text: &'a str) -> Option<Self> {
        let bytes = text.as_bytes();
        let has_dollar = bytes.contains(&b'$');
        let has_comment_open = bytes.windows(2).any(|w| w == b"/*");
        if !has_dollar && !has_comment_open {
            return None;
        }

        let mut openers: HashMap<usize, (usize, &'a str, TokenKind)> = HashMap::new();
        let mut closers: HashMap<&'a str, Vec<(usize, usize)>> = HashMap::new();

        if has_dollar {
            // Find every `$((?:[_A-ZÀ-Ü]\w*)?)$` including overlapping occurrences (e.g. `$$$$`).
            let len = bytes.len();
            let mut i = 0;
            while i < len {
                if bytes[i] == b'$' {
                    let after_first = i + 1;
                    if after_first < len {
                        let tag_end = if bytes[after_first] == b'$' {
                            Some(after_first + 1)
                        } else if let Some(ch) = next_char(text, after_first) {
                            if is_sql_letter_or_underscore(ch) {
                                let mut j = after_first + ch.len_utf8();
                                while let Some(c) = next_char(text, j) {
                                    if is_word_char(c) {
                                        j += c.len_utf8();
                                    } else {
                                        break;
                                    }
                                }
                                if j < len && bytes[j] == b'$' {
                                    Some(j + 1)
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        };

                        if let Some(end) = tag_end {
                            let tag = &text[i..end];
                            closers.entry(tag).or_default().push((i, end));
                            let opener_ok = match prev_char(text, i) {
                                None => true,
                                Some(p) => !is_word_char(p) && p != '"' && p != '$',
                            };
                            if opener_ok {
                                openers.insert(i, (end, tag, TokenKind::Literal));
                            }
                        }
                    }
                }
                i += 1;
            }
        }

        if has_comment_open {
            let len = bytes.len();
            let comment_closers = closers.entry("/*").or_default();
            let mut i = 0;
            while i + 1 < len {
                if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                    if i + 2 < len && bytes[i + 2] == b'+' {
                        openers.insert(i, (i + 3, "/*", TokenKind::CommentMultilineHint));
                    } else {
                        openers.insert(i, (i + 2, "/*", TokenKind::CommentMultiline));
                    }
                } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    comment_closers.push((i, i + 2));
                }
                i += 1;
            }
        }

        Some(Self { openers, closers })
    }

    #[inline]
    fn resolve(&self, pos: usize) -> Option<(usize, TokenKind)> {
        let &(opener_end, tag, kind) = self.openers.get(&pos)?;
        let list = self.closers.get(tag)?;
        let idx = list.partition_point(|&(start, _)| start < opener_end);
        list.get(idx).map(|&(_, end)| (end, kind))
    }
}

/// Match single-line comment ending at `\r\n`, `\r`, `\n`, or EOF.
#[inline]
fn scan_to_eol(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut i = start;
    while i < len {
        match bytes[i] {
            b'\r' => {
                return if i + 1 < len && bytes[i + 1] == b'\n' {
                    i + 2
                } else {
                    i + 1
                };
            }
            b'\n' => return i + 1,
            _ => i += 1,
        }
    }
    len
}

/// Match `` `(``|[^`])*` `` in O(n) worst case.
#[inline]
fn scan_backtick(bytes: &[u8], pos: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = pos + 1;
    let mut last_close = None;
    while i < len {
        if bytes[i] == b'`' {
            last_close = Some(i + 1);
            if i + 1 < len && bytes[i + 1] == b'`' {
                i += 2;
                continue;
            }
            return last_close;
        }
        i += 1;
    }
    last_close
}

/// Match `´(´´|[^´])*´` in O(n) worst case (`´` is U+00B4, UTF-8 `[0xC2, 0xB4]`).
#[inline]
fn scan_acute(bytes: &[u8], pos: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = pos + 2;
    let mut last_close = None;
    while i + 1 < len {
        if bytes[i] == 0xC2 && bytes[i + 1] == 0xB4 {
            last_close = Some(i + 2);
            if i + 3 < len && bytes[i + 2] == 0xC2 && bytes[i + 3] == 0xB4 {
                i += 4;
                continue;
            }
            return last_close;
        }
        i += 1;
    }
    last_close
}

/// Match `'(''|\\'|[^'])*'` or `"(""|\\"|[^"])*"` in O(n) worst case.
///
/// If ANY closing quote exists anywhere after `pos`, `last_close` is guaranteed
/// `Some(...)` (matching Python's backtracking longest-match semantics exactly).
/// If `None`, zero matching quotes remain in `bytes[pos + 1..]`, so across the
/// entire input each byte is scanned at most twice.
#[inline]
fn scan_quoted(bytes: &[u8], pos: usize, quote: u8) -> Option<usize> {
    let len = bytes.len();
    let mut i = pos + 1;
    let mut last_close = None;
    while i < len {
        let b = bytes[i];
        if b == quote {
            last_close = Some(i + 1);
            if i + 1 < len && bytes[i + 1] == quote {
                i += 2;
                continue;
            }
            return last_close;
        }
        if b == b'\\' && i + 1 < len && bytes[i + 1] == quote {
            last_close = Some(i + 2);
            i += 2;
            continue;
        }
        i += 1;
    }
    last_close
}

/// Match `(r'(?![_A-ZÀ-Ü])-?0x[\dA-F]+', Number.Hexadecimal)` (actually `-?0x[\dA-F]+`).
#[inline]
fn scan_hex(bytes: &[u8], pos: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = pos;
    if i < len && bytes[i] == b'-' {
        i += 1;
    }
    if i + 2 >= len || bytes[i] != b'0' || (bytes[i + 1] != b'x' && bytes[i + 1] != b'X') {
        return None;
    }
    i += 2;
    let start_digits = i;
    while i < len && bytes[i].is_ascii_hexdigit() {
        i += 1;
    }
    if i > start_digits {
        Some(i)
    } else {
        None
    }
}

/// Match `-?\d+(\.\d+)?E-?\d+` (case-insensitive `E`).
#[inline]
fn scan_sci_float(bytes: &[u8], pos: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = pos;
    if i < len && bytes[i] == b'-' {
        i += 1;
    }
    let d1 = i;
    while i < len && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == d1 {
        return None;
    }
    if i < len && bytes[i] == b'.' {
        let d2 = i + 1;
        let mut j = d2;
        while j < len && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j > d2 {
            i = j;
        } else {
            return None;
        }
    }
    if i >= len || (bytes[i] != b'e' && bytes[i] != b'E') {
        return None;
    }
    i += 1;
    if i < len && bytes[i] == b'-' {
        i += 1;
    }
    let d3 = i;
    while i < len && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > d3 {
        Some(i)
    } else {
        None
    }
}

/// Match `(?![_A-ZÀ-Ü])-?(\d+(\.\d*)|\.\d+)(?![_A-ZÀ-Ü])`.
#[inline]
fn scan_float(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = pos;
    if i < len && bytes[i] == b'-' {
        i += 1;
    }
    if i >= len {
        return None;
    }
    if bytes[i] == b'.' {
        let d_start = i + 1;
        let mut j = d_start;
        while j < len && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if j == d_start {
            return None;
        }
        if let Some(ch) = next_char(text, j) {
            if is_sql_letter_or_underscore(ch) {
                if j - d_start >= 2 {
                    return Some(j - 1);
                }
                return None;
            }
        }
        return Some(j);
    }
    if bytes[i].is_ascii_digit() {
        while i < len && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i >= len || bytes[i] != b'.' {
            return None;
        }
        let dot_pos = i;
        let mut j = dot_pos + 1;
        while j < len && bytes[j].is_ascii_digit() {
            j += 1;
        }
        if let Some(ch) = next_char(text, j) {
            if is_sql_letter_or_underscore(ch) {
                if j > dot_pos + 1 {
                    // Backtrack one fractional digit (or down to `digits.`).
                    return Some(j - 1);
                }
                return None;
            }
        }
        return Some(j);
    }
    None
}

/// Match `(?![_A-ZÀ-Ü])-?\d+(?![_A-ZÀ-Ü])`.
#[inline]
fn scan_integer(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = pos;
    if i < len && bytes[i] == b'-' {
        i += 1;
    }
    let d_start = i;
    while i < len && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == d_start {
        return None;
    }
    if let Some(ch) = next_char(text, i) {
        if is_sql_letter_or_underscore(ch) {
            if i - d_start >= 2 {
                return Some(i - 1);
            }
            return None;
        }
    }
    Some(i)
}

/// Match `((LEFT\s+|RIGHT\s+|FULL\s+)?(INNER\s+|OUTER\s+|STRAIGHT\s+)?|(CROSS\s+|NATURAL\s+)?)?JOIN\b`.
fn match_join(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    // Fast path: plain JOIN
    if let Some(end) = match_kw_wb(text, pos, b"JOIN") {
        return Some(end);
    }
    // Branch 2: (CROSS\s+|NATURAL\s+)JOIN\b
    for prefix in [b"CROSS".as_slice(), b"NATURAL".as_slice()] {
        if let Some(after) = match_ascii_ci(bytes, pos, prefix) {
            if let Some(after_ws) = skip_ws_plus(text, after) {
                if let Some(end) = match_kw_wb(text, after_ws, b"JOIN") {
                    return Some(end);
                }
            }
        }
    }
    // Branch 1: (LEFT\s+|RIGHT\s+|FULL\s+)?(INNER\s+|OUTER\s+|STRAIGHT\s+)?JOIN\b
    let mut cur = pos;
    let mut matched_any = false;
    for dir in [b"LEFT".as_slice(), b"RIGHT".as_slice(), b"FULL".as_slice()] {
        if let Some(after) = match_ascii_ci(bytes, cur, dir) {
            if let Some(after_ws) = skip_ws_plus(text, after) {
                cur = after_ws;
                matched_any = true;
                break;
            }
        }
    }
    for kind in [
        b"INNER".as_slice(),
        b"OUTER".as_slice(),
        b"STRAIGHT".as_slice(),
    ] {
        if let Some(after) = match_ascii_ci(bytes, cur, kind) {
            if let Some(after_ws) = skip_ws_plus(text, after) {
                cur = after_ws;
                matched_any = true;
                break;
            }
        }
    }
    if matched_any {
        return match_kw_wb(text, cur, b"JOIN");
    }
    None
}

/// Match `END(\s+IF|\s+LOOP|\s+WHILE|\s+FOR|\s+CASE)?\b`.
fn match_end_kw(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let after_end = match_ascii_ci(bytes, pos, b"END")?;
    if let Some(after_ws) = skip_ws_plus(text, after_end) {
        for suffix in [
            b"IF".as_slice(),
            b"LOOP".as_slice(),
            b"WHILE".as_slice(),
            b"FOR".as_slice(),
            b"CASE".as_slice(),
        ] {
            if let Some(end) = match_kw_wb(text, after_ws, suffix) {
                return Some(end);
            }
        }
    }
    if is_word_boundary_after(text, after_end) {
        Some(after_end)
    } else {
        None
    }
}

/// Match `IF\s+(NOT\s+)?EXISTS\b`.
fn match_if_exists(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let after_if = match_ascii_ci(bytes, pos, b"IF")?;
    let mut cur = skip_ws_plus(text, after_if)?;
    if let Some(after_not) = match_ascii_ci(bytes, cur, b"NOT") {
        if let Some(after_ws) = skip_ws_plus(text, after_not) {
            cur = after_ws;
        }
    }
    match_kw_wb(text, cur, b"EXISTS")
}

/// Match `(ASC|DESC)(\s+NULLS\s+(FIRST|LAST))?\b`.
fn match_order_dir(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let after =
        match_ascii_ci(bytes, pos, b"ASC").or_else(|| match_ascii_ci(bytes, pos, b"DESC"))?;
    if let Some(after_ws) = skip_ws_plus(text, after) {
        if let Some(after_nulls) = match_ascii_ci(bytes, after_ws, b"NULLS") {
            if let Some(after_ws2) = skip_ws_plus(text, after_nulls) {
                if let Some(end) = match_kw_wb(text, after_ws2, b"FIRST")
                    .or_else(|| match_kw_wb(text, after_ws2, b"LAST"))
                {
                    return Some(end);
                }
            }
        }
    }
    if is_word_boundary_after(text, after) {
        Some(after)
    } else {
        None
    }
}

/// Match `NULLS\s+(FIRST|LAST)\b`.
fn match_nulls_order(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let after = match_ascii_ci(bytes, pos, b"NULLS")?;
    let cur = skip_ws_plus(text, after)?;
    match_kw_wb(text, cur, b"FIRST").or_else(|| match_kw_wb(text, cur, b"LAST"))
}

/// Match `CREATE(\s+OR\s+REPLACE)?\b`.
fn match_create_ddl(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let after = match_ascii_ci(bytes, pos, b"CREATE")?;
    if let Some(ws1) = skip_ws_plus(text, after) {
        if let Some(after_or) = match_ascii_ci(bytes, ws1, b"OR") {
            if let Some(ws2) = skip_ws_plus(text, after_or) {
                if let Some(end) = match_kw_wb(text, ws2, b"REPLACE") {
                    return Some(end);
                }
            }
        }
    }
    if is_word_boundary_after(text, after) {
        Some(after)
    } else {
        None
    }
}

/// Match two-word keyword `W1\s+W2\b`.
#[inline]
fn match_two_word_kw(text: &str, bytes: &[u8], pos: usize, w1: &[u8], w2: &[u8]) -> Option<usize> {
    let after = match_ascii_ci(bytes, pos, w1)?;
    let ws = skip_ws_plus(text, after)?;
    match_kw_wb(text, ws, w2)
}

/// Match `GO(\s\d+)\b` (single whitespace char followed by 1+ digits).
fn match_go_num(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let after = match_ascii_ci(bytes, pos, b"GO")?;
    let ws_ch = next_char(text, after)?;
    if !is_sql_ws(ws_ch) {
        return None;
    }
    let mut cur = after + ws_ch.len_utf8();
    let d_start = cur;
    while let Some(c) = next_char(text, cur) {
        if c.is_ascii_digit() {
            cur += 1;
        } else {
            break;
        }
    }
    if cur > d_start && is_word_boundary_after(text, cur) {
        Some(cur)
    } else {
        None
    }
}

/// Match `(LATERAL\s+VIEW\s+)(EXPLODE|INLINE|PARSE_URL_TUPLE|POSEXPLODE|STACK)\b`.
fn match_lateral_view(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let a1 = match_ascii_ci(bytes, pos, b"LATERAL")?;
    let w1 = skip_ws_plus(text, a1)?;
    let a2 = match_ascii_ci(bytes, w1, b"VIEW")?;
    let w2 = skip_ws_plus(text, a2)?;
    for func in [
        b"EXPLODE".as_slice(),
        b"INLINE".as_slice(),
        b"PARSE_URL_TUPLE".as_slice(),
        b"POSEXPLODE".as_slice(),
        b"STACK".as_slice(),
    ] {
        if let Some(end) = match_kw_wb(text, w2, func) {
            return Some(end);
        }
    }
    None
}

/// Match `(AT|WITH')\s+TIME\s+ZONE\s+'[^']+'`.
fn match_tz_cast(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let a1 = match_ascii_ci(bytes, pos, b"AT").or_else(|| match_ascii_ci(bytes, pos, b"WITH'"))?;
    let w1 = skip_ws_plus(text, a1)?;
    let a2 = match_ascii_ci(bytes, w1, b"TIME")?;
    let w2 = skip_ws_plus(text, a2)?;
    let a3 = match_ascii_ci(bytes, w2, b"ZONE")?;
    let w3 = skip_ws_plus(text, a3)?;
    if w3 >= bytes.len() || bytes[w3] != b'\'' {
        return None;
    }
    let mut i = w3 + 1;
    let start = i;
    while i < bytes.len() && bytes[i] != b'\'' {
        i += 1;
    }
    if i > start && i < bytes.len() && bytes[i] == b'\'' {
        Some(i + 1)
    } else {
        None
    }
}

/// Match `(NOT\s+)?(LIKE|ILIKE|RLIKE)\b`.
fn match_like_op(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let mut cur = pos;
    if let Some(after_not) = match_ascii_ci(bytes, cur, b"NOT") {
        if let Some(ws) = skip_ws_plus(text, after_not) {
            cur = ws;
        }
    }
    match_kw_wb(text, cur, b"LIKE")
        .or_else(|| match_kw_wb(text, cur, b"ILIKE"))
        .or_else(|| match_kw_wb(text, cur, b"RLIKE"))
}

/// Match `(NOT\s+)?(REGEXP)(\s+(BINARY))?\b`.
fn match_regexp_op(text: &str, bytes: &[u8], pos: usize) -> Option<usize> {
    let mut cur = pos;
    if let Some(after_not) = match_ascii_ci(bytes, cur, b"NOT") {
        if let Some(ws) = skip_ws_plus(text, after_not) {
            cur = ws;
        }
    }
    let after_re = match_ascii_ci(bytes, cur, b"REGEXP")?;
    if let Some(ws) = skip_ws_plus(text, after_re) {
        if let Some(end) = match_kw_wb(text, ws, b"BINARY") {
            return Some(end);
        }
    }
    if is_word_boundary_after(text, after_re) {
        Some(after_re)
    } else {
        None
    }
}

/// Match multi-word / special keyword rules from `SQL_REGEX` lines 174–195.
fn match_compound_keyword(text: &str, bytes: &[u8], pos: usize) -> Option<(usize, TokenKind)> {
    let first = bytes[pos].to_ascii_uppercase();
    match first {
        b'A' => {
            if let Some(end) = match_order_dir(text, bytes, pos) {
                return Some((end, TokenKind::KeywordOrder));
            }
            if let Some(end) = match_tz_cast(text, bytes, pos) {
                return Some((end, TokenKind::KeywordTzCast));
            }
        }
        b'C' => {
            if let Some(end) = match_join(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_create_ddl(text, bytes, pos) {
                return Some((end, TokenKind::KeywordDdl));
            }
        }
        b'D' => {
            if let Some(end) = match_order_dir(text, bytes, pos) {
                return Some((end, TokenKind::KeywordOrder));
            }
            if let Some(end) = match_two_word_kw(text, bytes, pos, b"DOUBLE", b"PRECISION") {
                return Some((end, TokenKind::NameBuiltin));
            }
        }
        b'E' => {
            if let Some(end) = match_end_kw(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
        }
        b'F' => {
            if let Some(end) = match_join(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
        }
        b'G' => {
            if let Some(end) = match_two_word_kw(text, bytes, pos, b"GROUP", b"BY") {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_go_num(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
        }
        b'H' => {
            if let Some(end) = match_two_word_kw(text, bytes, pos, b"HANDLER", b"FOR") {
                return Some((end, TokenKind::Keyword));
            }
        }
        b'I' => {
            if let Some(end) = match_join(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_if_exists(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_like_op(text, bytes, pos) {
                return Some((end, TokenKind::OperatorComparison));
            }
        }
        b'J' => {
            if let Some(end) = match_join(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
        }
        b'L' => {
            if let Some(end) = match_join(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_lateral_view(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_like_op(text, bytes, pos) {
                return Some((end, TokenKind::OperatorComparison));
            }
        }
        b'N' => {
            if let Some(end) = match_join(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_two_word_kw(text, bytes, pos, b"NOT", b"NULL") {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_nulls_order(text, bytes, pos) {
                return Some((end, TokenKind::KeywordOrder));
            }
            if let Some(end) = match_like_op(text, bytes, pos) {
                return Some((end, TokenKind::OperatorComparison));
            }
            if let Some(end) = match_regexp_op(text, bytes, pos) {
                return Some((end, TokenKind::OperatorComparison));
            }
        }
        b'O' => {
            if let Some(end) = match_join(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_two_word_kw(text, bytes, pos, b"ORDER", b"BY") {
                return Some((end, TokenKind::Keyword));
            }
        }
        b'P' => {
            if let Some(end) = match_two_word_kw(text, bytes, pos, b"PRIMARY", b"KEY") {
                return Some((end, TokenKind::Keyword));
            }
        }
        b'R' => {
            if let Some(end) = match_join(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
            if let Some(end) = match_like_op(text, bytes, pos) {
                return Some((end, TokenKind::OperatorComparison));
            }
            if let Some(end) = match_regexp_op(text, bytes, pos) {
                return Some((end, TokenKind::OperatorComparison));
            }
        }
        b'S' => {
            if let Some(end) = match_join(text, bytes, pos) {
                return Some((end, TokenKind::Keyword));
            }
        }
        b'U' => {
            if let Some(end) = match_two_word_kw(text, bytes, pos, b"UNION", b"ALL") {
                return Some((end, TokenKind::Keyword));
            }
        }
        b'W' => {
            if let Some(end) = match_tz_cast(text, bytes, pos) {
                return Some((end, TokenKind::KeywordTzCast));
            }
        }
        _ => {}
    }
    None
}

/// Tokenize SQL text into a flat vector of zero-copy `(TokenKind, &str)` tokens.
pub fn tokenize<'a>(text: &'a str) -> Vec<LexToken<'a>> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return Vec::new();
    }

    let spans = DelimitedSpans::build(text);
    let mut out = Vec::with_capacity((len / 4).max(16));
    let mut pos = 0usize;

    while pos < len {
        // 0. Pre-indexed dollar-quoted literals and multiline comments.
        if let Some(ref s) = spans {
            if let Some((end, kind)) = s.resolve(pos) {
                out.push(LexToken {
                    kind,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
        }

        let b = bytes[pos];

        // 1–2. Single-line comments: `(--|# )\+?.*?(\r\n|\r|\n|$)`
        if b == b'-' && pos + 1 < len && bytes[pos + 1] == b'-' {
            let is_hint = pos + 2 < len && bytes[pos + 2] == b'+';
            let end = scan_to_eol(bytes, pos + 2);
            out.push(LexToken {
                kind: if is_hint {
                    TokenKind::CommentSingleHint
                } else {
                    TokenKind::CommentSingle
                },
                value: &text[pos..end],
            });
            pos = end;
            continue;
        }
        if b == b'#' && pos + 1 < len && bytes[pos + 1] == b' ' {
            let is_hint = pos + 2 < len && bytes[pos + 2] == b'+';
            let end = scan_to_eol(bytes, pos + 2);
            out.push(LexToken {
                kind: if is_hint {
                    TokenKind::CommentSingleHint
                } else {
                    TokenKind::CommentSingle
                },
                value: &text[pos..end],
            });
            pos = end;
            continue;
        }

        // 3. Newlines: `(\r\n|\r|\n)`
        if b == b'\r' {
            let end = if pos + 1 < len && bytes[pos + 1] == b'\n' {
                pos + 2
            } else {
                pos + 1
            };
            out.push(LexToken {
                kind: TokenKind::Newline,
                value: &text[pos..end],
            });
            pos = end;
            continue;
        }
        if b == b'\n' {
            out.push(LexToken {
                kind: TokenKind::Newline,
                value: &text[pos..pos + 1],
            });
            pos += 1;
            continue;
        }

        // 4. Single whitespace char (`\s+?` emits one whitespace char per token).
        if b == b' ' || b == b'\t' || b == 0x0B || b == 0x0C || (0x1C..=0x1F).contains(&b) {
            out.push(LexToken {
                kind: TokenKind::Whitespace,
                value: &text[pos..pos + 1],
            });
            pos += 1;
            continue;
        }

        // 5–6. `:=` and `::`
        if b == b':' && pos + 1 < len {
            if bytes[pos + 1] == b'=' {
                out.push(LexToken {
                    kind: TokenKind::Assignment,
                    value: &text[pos..pos + 2],
                });
                pos += 2;
                continue;
            }
            if bytes[pos + 1] == b':' {
                out.push(LexToken {
                    kind: TokenKind::Punctuation,
                    value: &text[pos..pos + 2],
                });
                pos += 2;
                continue;
            }
        }

        // 7. `*`
        if b == b'*' {
            out.push(LexToken {
                kind: TokenKind::Wildcard,
                value: &text[pos..pos + 1],
            });
            pos += 1;
            continue;
        }

        // 8. Backtick identifier `` `(``|[^`])*` ``
        if b == b'`' {
            if let Some(end) = scan_backtick(bytes, pos) {
                out.push(LexToken {
                    kind: TokenKind::Name,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
        }

        // 9. Acute-accent identifier `´(´´|[^´])*´`
        if b == 0xC2 && pos + 1 < len && bytes[pos + 1] == 0xB4 {
            if let Some(end) = scan_acute(bytes, pos) {
                out.push(LexToken {
                    kind: TokenKind::Name,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
        }

        // 10. `?` placeholder
        if b == b'?' {
            out.push(LexToken {
                kind: TokenKind::NamePlaceholder,
                value: &text[pos..pos + 1],
            });
            pos += 1;
            continue;
        }

        // 11. `%(\(\w+\))?s` placeholder
        if b == b'%' {
            if pos + 1 < len && (bytes[pos + 1] == b's' || bytes[pos + 1] == b'S') {
                out.push(LexToken {
                    kind: TokenKind::NamePlaceholder,
                    value: &text[pos..pos + 2],
                });
                pos += 2;
                continue;
            }
            if pos + 1 < len && bytes[pos + 1] == b'(' {
                let mut j = pos + 2;
                let w_start = j;
                while let Some(c) = next_char(text, j) {
                    if is_word_char(c) {
                        j += c.len_utf8();
                    } else {
                        break;
                    }
                }
                if j > w_start
                    && j + 1 < len
                    && bytes[j] == b')'
                    && (bytes[j + 1] == b's' || bytes[j + 1] == b'S')
                {
                    let end = j + 2;
                    out.push(LexToken {
                        kind: TokenKind::NamePlaceholder,
                        value: &text[pos..end],
                    });
                    pos = end;
                    continue;
                }
            }
        }

        // 12. `(?<!\w)[$:?]\w+` placeholder
        if (b == b'$' || b == b':') && !prev_char(text, pos).is_some_and(is_word_char) {
            let mut j = pos + 1;
            while let Some(c) = next_char(text, j) {
                if is_word_char(c) {
                    j += c.len_utf8();
                } else {
                    break;
                }
            }
            if j > pos + 1 {
                out.push(LexToken {
                    kind: TokenKind::NamePlaceholder,
                    value: &text[pos..j],
                });
                pos = j;
                continue;
            }
        }

        // 13. `\\\w+` command
        if b == b'\\' {
            let mut j = pos + 1;
            while let Some(c) = next_char(text, j) {
                if is_word_char(c) {
                    j += c.len_utf8();
                } else {
                    break;
                }
            }
            if j > pos + 1 {
                out.push(LexToken {
                    kind: TokenKind::Command,
                    value: &text[pos..j],
                });
                pos = j;
                continue;
            }
        }

        // 14. `(CASE|IN|VALUES|USING|FROM|AS)\b`
        if b.is_ascii_alphabetic() {
            let special = match b.to_ascii_uppercase() {
                b'A' => match_kw_wb(text, pos, b"AS"),
                b'C' => match_kw_wb(text, pos, b"CASE"),
                b'F' => match_kw_wb(text, pos, b"FROM"),
                b'I' => match_kw_wb(text, pos, b"IN"),
                b'U' => match_kw_wb(text, pos, b"USING"),
                b'V' => match_kw_wb(text, pos, b"VALUES"),
                _ => None,
            };
            if let Some(end) = special {
                out.push(LexToken {
                    kind: TokenKind::Keyword,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
        }

        // 15. `(@|##|#)[A-ZÀ-Ü]\w+`
        if b == b'@' || b == b'#' {
            let prefix_end = if b == b'#' && pos + 1 < len && bytes[pos + 1] == b'#' {
                pos + 2
            } else {
                pos + 1
            };
            if let Some(first_c) = next_char(text, prefix_end) {
                if is_sql_letter(first_c) {
                    let after_first = prefix_end + first_c.len_utf8();
                    let mut j = after_first;
                    while let Some(c) = next_char(text, j) {
                        if is_word_char(c) {
                            j += c.len_utf8();
                        } else {
                            break;
                        }
                    }
                    if j > after_first {
                        out.push(LexToken {
                            kind: TokenKind::Name,
                            value: &text[pos..j],
                        });
                        pos = j;
                        continue;
                    }
                }
            }
        }

        // Non-ASCII whitespace check before identifier checks.
        if b >= 0x80 {
            if let Some(ch) = next_char(text, pos) {
                if is_sql_ws(ch) {
                    let end = pos + ch.len_utf8();
                    out.push(LexToken {
                        kind: TokenKind::Whitespace,
                        value: &text[pos..end],
                    });
                    pos = end;
                    continue;
                }
            }
        }

        // 16–18. Member access / function-call lookahead & lookbehind for `[A-ZÀ-Ü]\w*`:
        //   - `[A-ZÀ-Ü]\w*(?=\s*\.(?!\d))` -> Name
        //   - `(?<=\.)[A-ZÀ-Ü]\w*`         -> Name
        //   - `[A-ZÀ-Ü]\w*(?=\()`          -> Name
        if let Some(first_c) = next_char(text, pos) {
            if is_sql_letter(first_c) {
                let mut w_end = pos + first_c.len_utf8();
                while let Some(c) = next_char(text, w_end) {
                    if is_word_char(c) {
                        w_end += c.len_utf8();
                    } else {
                        break;
                    }
                }
                let after_ws = skip_ws_star(text, w_end);
                let followed_by_dot_non_digit = after_ws < len
                    && bytes[after_ws] == b'.'
                    && !(after_ws + 1 < len && bytes[after_ws + 1].is_ascii_digit());
                let preceded_by_dot = pos > 0 && bytes[pos - 1] == b'.';
                let followed_by_lparen = w_end < len && bytes[w_end] == b'(';
                if followed_by_dot_non_digit || preceded_by_dot || followed_by_lparen {
                    out.push(LexToken {
                        kind: TokenKind::Name,
                        value: &text[pos..w_end],
                    });
                    pos = w_end;
                    continue;
                }
            }
        }

        // 19–22. Numbers: hex, scientific float, decimal float, integer.
        if b == b'-' || b == b'.' || b.is_ascii_digit() {
            if let Some(end) = scan_hex(bytes, pos) {
                out.push(LexToken {
                    kind: TokenKind::NumberHexadecimal,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
            if let Some(end) = scan_sci_float(bytes, pos) {
                out.push(LexToken {
                    kind: TokenKind::NumberFloat,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
            if let Some(end) = scan_float(text, bytes, pos) {
                out.push(LexToken {
                    kind: TokenKind::NumberFloat,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
            if let Some(end) = scan_integer(text, bytes, pos) {
                out.push(LexToken {
                    kind: TokenKind::NumberInteger,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
        }

        // 23. Single-quoted string: `'(''|\\'|[^'])*'`
        if b == b'\'' {
            if let Some(end) = scan_quoted(bytes, pos, b'\'') {
                out.push(LexToken {
                    kind: TokenKind::StringSingle,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
        }

        // 24–25. Double-quoted string symbol: `"(""|\\"|[^"])*"`
        if b == b'"' {
            if let Some(end) = scan_quoted(bytes, pos, b'"') {
                out.push(LexToken {
                    kind: TokenKind::StringSymbol,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
        }

        // 26. SQLite/MSSQL bracketed name: `(?<![\w\])])(\[[^\]\[]+\])`
        if b == b'[' {
            let ok_prev = match prev_char(text, pos) {
                None => true,
                Some(p) => !is_word_char(p) && p != ']' && p != ')',
            };
            if ok_prev {
                let mut i = pos + 1;
                while i < len && bytes[i] != b']' && bytes[i] != b'[' {
                    i += 1;
                }
                if i > pos + 1 && i < len && bytes[i] == b']' {
                    let end = i + 1;
                    out.push(LexToken {
                        kind: TokenKind::Name,
                        value: &text[pos..end],
                    });
                    pos = end;
                    continue;
                }
            }
        }

        // 27–41. Multi-word / compound keywords.
        if b.is_ascii_alphabetic() {
            if let Some((end, kind)) = match_compound_keyword(text, bytes, pos) {
                out.push(LexToken {
                    kind,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
        }

        // 42. Generic word / keyword: `\w[$#\w]*`
        if let Some(ch) = next_char(text, pos) {
            if is_word_char(ch) {
                let mut end = pos + ch.len_utf8();
                while let Some(c) = next_char(text, end) {
                    if is_word_char(c) || c == '$' || c == '#' {
                        end += c.len_utf8();
                    } else {
                        break;
                    }
                }
                let word = &text[pos..end];
                let kind = lookup_keyword(word);
                out.push(LexToken { kind, value: word });
                pos = end;
                continue;
            }
        }

        // 43. Punctuation: `[;:()\[\],\.]`
        if matches!(b, b';' | b':' | b'(' | b')' | b'[' | b']' | b',' | b'.') {
            out.push(LexToken {
                kind: TokenKind::Punctuation,
                value: &text[pos..pos + 1],
            });
            pos += 1;
            continue;
        }

        // 44. JSON / special operators: `(\->>?|#>>?|@>|<@|\?\|?|\?&|\-|#\-)`
        if b == b'-' {
            let end = if pos + 2 < len && bytes[pos + 1] == b'>' && bytes[pos + 2] == b'>' {
                pos + 3
            } else if pos + 1 < len && bytes[pos + 1] == b'>' {
                pos + 2
            } else {
                pos + 1
            };
            out.push(LexToken {
                kind: TokenKind::Operator,
                value: &text[pos..end],
            });
            pos = end;
            continue;
        }
        if b == b'#' && pos + 1 < len {
            if bytes[pos + 1] == b'>' {
                let end = if pos + 2 < len && bytes[pos + 2] == b'>' {
                    pos + 3
                } else {
                    pos + 2
                };
                out.push(LexToken {
                    kind: TokenKind::Operator,
                    value: &text[pos..end],
                });
                pos = end;
                continue;
            }
            if bytes[pos + 1] == b'-' {
                out.push(LexToken {
                    kind: TokenKind::Operator,
                    value: &text[pos..pos + 2],
                });
                pos += 2;
                continue;
            }
        }
        if b == b'@' && pos + 1 < len && bytes[pos + 1] == b'>' {
            out.push(LexToken {
                kind: TokenKind::Operator,
                value: &text[pos..pos + 2],
            });
            pos += 2;
            continue;
        }
        if b == b'<' && pos + 1 < len && bytes[pos + 1] == b'@' {
            out.push(LexToken {
                kind: TokenKind::Operator,
                value: &text[pos..pos + 2],
            });
            pos += 2;
            continue;
        }

        // 45. Comparison operators: `[<>=~!]+`
        if matches!(b, b'<' | b'>' | b'=' | b'~' | b'!') {
            let mut end = pos + 1;
            while end < len && matches!(bytes[end], b'<' | b'>' | b'=' | b'~' | b'!') {
                end += 1;
            }
            out.push(LexToken {
                kind: TokenKind::OperatorComparison,
                value: &text[pos..end],
            });
            pos = end;
            continue;
        }

        // 46. General operators: `[+/@#%^&|^-]+`
        if matches!(
            b,
            b'+' | b'/' | b'@' | b'#' | b'%' | b'^' | b'&' | b'|' | b'-'
        ) {
            let mut end = pos + 1;
            while end < len
                && matches!(
                    bytes[end],
                    b'+' | b'/' | b'@' | b'#' | b'%' | b'^' | b'&' | b'|' | b'-'
                )
            {
                end += 1;
            }
            out.push(LexToken {
                kind: TokenKind::Operator,
                value: &text[pos..end],
            });
            pos = end;
            continue;
        }

        // Fallback: unrecognized single character -> Token.Error
        let ch_len = next_char(text, pos).map_or(1, char::len_utf8);
        out.push(LexToken {
            kind: TokenKind::Error,
            value: &text[pos..pos + ch_len],
        });
        pos += ch_len;
    }

    out
}
