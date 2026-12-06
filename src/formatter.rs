//! Pure-Rust O(n) SQL formatting pipeline mirroring `sqlparse.formatter` and `sqlparse.filters`.

use crate::ast::{token_next_by, token_next_ws, token_prev_ws, GroupKind, Node};
use crate::grouping::{group, GroupingLimits, ParseError};
use crate::lexer::tokenize;
use crate::splitter::split_token_ranges;
use crate::tokens::TokenKind;

/// Case transformation mode for keywords or identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseMode {
    Upper,
    Lower,
    Capitalize,
}

/// Output code-snippet language format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Sql,
    Python,
    Php,
}

/// Validated formatting options matching `sqlparse.formatter.validate_options`.
#[derive(Debug, Clone)]
pub struct FormatOptions {
    pub keyword_case: Option<CaseMode>,
    pub identifier_case: Option<CaseMode>,
    pub output_format: Option<OutputFormat>,
    pub strip_comments: bool,
    pub use_space_around_operators: bool,
    pub strip_whitespace: bool,
    pub truncate_strings: Option<usize>,
    pub truncate_char: String,
    pub reindent: bool,
    pub reindent_aligned: bool,
    pub indent_after_first: bool,
    pub indent_columns: bool,
    pub indent_tabs: bool,
    pub indent_width: usize,
    pub wrap_after: usize,
    pub comma_first: bool,
    pub compact: bool,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            keyword_case: None,
            identifier_case: None,
            output_format: None,
            strip_comments: false,
            use_space_around_operators: false,
            strip_whitespace: false,
            truncate_strings: None,
            truncate_char: "[...]".to_string(),
            reindent: false,
            reindent_aligned: false,
            indent_after_first: false,
            indent_columns: false,
            indent_tabs: false,
            indent_width: 2,
            wrap_after: 0,
            comma_first: false,
            compact: false,
        }
    }
}

impl FormatOptions {
    #[inline]
    fn indent_char(&self) -> char {
        if self.indent_tabs {
            '\t'
        } else {
            ' '
        }
    }

    #[inline]
    fn needs_grouping(&self) -> bool {
        self.use_space_around_operators
            || self.strip_comments
            || self.strip_whitespace
            || self.reindent
            || self.reindent_aligned
    }
}

/// Apply Python-compatible `str.upper()`, `str.lower()`, or `str.capitalize()`.
fn apply_case(s: &str, mode: CaseMode) -> String {
    match mode {
        CaseMode::Upper => s.to_uppercase(),
        CaseMode::Lower => s.to_lowercase(),
        CaseMode::Capitalize => {
            let mut chars = s.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => {
                    let mut out = String::with_capacity(s.len());
                    for c in first.to_uppercase() {
                        out.push(c);
                    }
                    for c in chars {
                        for lc in c.to_lowercase() {
                            out.push(lc);
                        }
                    }
                    out
                }
            }
        }
    }
}

/// Split `text` on all unquoted newlines (`\r\n`, `\r`, `\n`), strictly O(n).
///
/// Mirrors `sqlparse.utils.split_unquoted_newlines` while guaranteeing linear time
/// on adversarial payloads with many unclosed quotes (GHSA-3r5h-5jcg-gmgg).
pub fn split_unquoted_newlines(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut lines = Vec::new();
    let mut line_start = 0usize;
    let mut pos = 0usize;
    let mut unclosed_squote = 0usize;
    let mut unclosed_dquote = 0usize;

    while pos < len {
        let b = bytes[pos];
        if b == b'\r' || b == b'\n' {
            lines.push(&text[line_start..pos]);
            pos += if b == b'\r' && pos + 1 < len && bytes[pos + 1] == b'\n' {
                2
            } else {
                1
            };
            line_start = pos;
        } else if b == b'"' || b == b'\'' {
            let unclosed_before = if b == b'"' {
                &mut unclosed_dquote
            } else {
                &mut unclosed_squote
            };
            if pos >= *unclosed_before {
                // Scan string content `(?:[^q\\]|\\.)*` (dot does not match `\n`,
                // matching Python's `re.compile(r'(?:[^"\\]|\\.)*')` without DOTALL).
                let mut cur = pos + 1;
                while cur < len {
                    let cb = bytes[cur];
                    if cb == b {
                        break;
                    }
                    if cb == b'\\' {
                        if cur + 1 < len && bytes[cur + 1] != b'\n' {
                            // Advance past `\` + one UTF-8 character (not `\n`).
                            let next_ch_len =
                                text[cur + 1..].chars().next().map_or(1, char::len_utf8);
                            cur += 1 + next_ch_len;
                            continue;
                        }
                        break;
                    }
                    cur += 1;
                }
                if cur < len && bytes[cur] == b {
                    pos = cur + 1;
                    continue;
                }
                *unclosed_before = cur;
            }
            pos += 1;
        } else {
            pos += 1;
        }
    }

    lines.push(&text[line_start..]);
    lines
}

/// Python `str.splitlines()` equivalent (splits on `\r\n`, `\n`, `\r`, `\x0b`, `\x0c`,
/// `\x1c`, `\x1d`, `\x1e`, `\u{0085}`, `\u{2028}`, `\u{2029}`).
fn py_splitlines(s: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut start = 0usize;
    let mut i = 0usize;

    while i < len {
        let b = bytes[i];
        if b == b'\r' {
            lines.push(&s[start..i]);
            i += if i + 1 < len && bytes[i + 1] == b'\n' {
                2
            } else {
                1
            };
            start = i;
        } else if matches!(b, b'\n' | 0x0B | 0x0C | 0x1C | 0x1D | 0x1E) {
            lines.push(&s[start..i]);
            i += 1;
            start = i;
        } else if b >= 0x80 {
            if let Some(ch) = s[i..].chars().next() {
                if matches!(ch, '\u{0085}' | '\u{2028}' | '\u{2029}') {
                    lines.push(&s[start..i]);
                    i += ch.len_utf8();
                    start = i;
                    continue;
                }
                i += ch.len_utf8();
            } else {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    if start < len {
        lines.push(&s[start..]);
    }
    lines
}

// ---------------------------------------------------------------------------
// Preprocess token filters
// ---------------------------------------------------------------------------

fn apply_token_filters(tokens: &mut [(TokenKind, String)], opts: &FormatOptions) {
    if let Some(mode) = opts.keyword_case {
        for (kind, val) in tokens.iter_mut() {
            if kind.is_keyword() {
                *val = apply_case(val, mode);
            }
        }
    }

    if let Some(mode) = opts.identifier_case {
        for (kind, val) in tokens.iter_mut() {
            if matches!(*kind, TokenKind::Name | TokenKind::StringSymbol) {
                let trimmed = val.trim();
                if !trimmed.is_empty() && !trimmed.starts_with('"') {
                    *val = apply_case(val, mode);
                }
            }
        }
    }

    if let Some(width) = opts.truncate_strings {
        for (kind, val) in tokens.iter_mut() {
            if *kind != TokenKind::StringSingle {
                continue;
            }
            let (quote, inner) = if val.starts_with("''") && val.len() >= 4 && val.ends_with("''") {
                ("''", &val[2..val.len() - 2])
            } else if val.len() >= 2 {
                ("'", &val[1..val.len() - 1])
            } else {
                continue;
            };
            if inner.chars().count() > width {
                let prefix: String = inner.chars().take(width).collect();
                *val = format!("{quote}{prefix}{}{quote}", opts.truncate_char);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Statement filters (SpacesAroundOperators, StripComments, StripWhitespace)
// ---------------------------------------------------------------------------

fn filter_spaces_around_operators(tlist: &mut Node) {
    if let Some(children) = tlist.children_mut() {
        for child in children.iter_mut() {
            if child.is_group() {
                filter_spaces_around_operators(child);
            }
        }
    }

    let mut tidx = token_next_by(tlist.children(), None, |t| {
        t.token_kind().is_some_and(TokenKind::is_operator)
    });

    while let Some(mut idx) = tidx {
        if let Some(nidx) = token_next_ws(tlist.children(), Some(idx), false) {
            if tlist.children()[nidx].token_kind() != Some(TokenKind::Whitespace) {
                // insert_after(idx, Whitespace(" "), skip_ws=True)
                let insert_pos = token_next_ws(tlist.children(), Some(idx), true);
                if let Some(children) = tlist.children_mut() {
                    let ws = Node::token(TokenKind::Whitespace, " ");
                    match insert_pos {
                        Some(pos) => children.insert(pos, ws),
                        None => children.push(ws),
                    }
                }
            }
        }

        if let Some(pidx) = token_prev_ws(tlist.children(), idx, false) {
            if tlist.children()[pidx].token_kind() != Some(TokenKind::Whitespace) {
                if let Some(children) = tlist.children_mut() {
                    children.insert(idx, Node::token(TokenKind::Whitespace, " "));
                    idx += 1;
                }
            }
        }

        tidx = token_next_by(tlist.children(), Some(idx), |t| {
            t.token_kind().is_some_and(TokenKind::is_operator)
        });
    }
}

fn comment_insert_token(node: &Node) -> Node {
    // Match `re.search(r'([\r\n]+) *$', token.value)`
    let val = node.to_sql_string();
    let trimmed_spaces = val.trim_end_matches(' ');
    let bytes = trimmed_spaces.as_bytes();
    let mut start = bytes.len();
    while start > 0 && matches!(bytes[start - 1], b'\r' | b'\n') {
        start -= 1;
    }
    if start < bytes.len() {
        Node::token(TokenKind::Newline, &trimmed_spaces[start..])
    } else {
        Node::token(TokenKind::Whitespace, " ")
    }
}

fn is_comment_node(node: &Node) -> bool {
    node.group_kind() == Some(GroupKind::Comment)
        || node.token_kind().is_some_and(TokenKind::is_comment)
}

fn is_sql_hint_node(node: &Node) -> bool {
    if node.token_kind().is_some_and(TokenKind::is_comment_hint) {
        return true;
    }
    if node.group_kind() == Some(GroupKind::Comment) {
        if let Some(first) = node.children().first() {
            return first.token_kind().is_some_and(TokenKind::is_comment_hint);
        }
    }
    false
}

fn filter_strip_comments(tlist: &mut Node) {
    if let Some(children) = tlist.children_mut() {
        for child in children.iter_mut() {
            if child.is_group() && child.group_kind() != Some(GroupKind::Comment) {
                filter_strip_comments(child);
            }
        }
        if !children.iter().any(is_comment_node) {
            return;
        }

        let old = std::mem::take(children);
        let len = old.len();
        let mut out: Vec<Node> = Vec::with_capacity(len);
        let mut iter = old.into_iter().peekable();

        while let Some(tok) = iter.next() {
            if !is_comment_node(&tok) || is_sql_hint_node(&tok) {
                out.push(tok);
                continue;
            }

            let prev_is_none_ws_or_lparen = match out.last() {
                None => true,
                Some(p) => p.is_whitespace() || p.matches_single(TokenKind::Punctuation, "("),
            };
            let next_is_none_ws_or_rparen = match iter.peek() {
                None => true,
                Some(n) => n.is_whitespace() || n.matches_single(TokenKind::Punctuation, ")"),
            };

            if prev_is_none_ws_or_lparen || next_is_none_ws_or_rparen {
                if let Some(prev) = out.last() {
                    if !prev.matches_single(TokenKind::Punctuation, "(") {
                        out.push(comment_insert_token(&tok));
                    }
                }
            } else {
                out.push(comment_insert_token(&tok));
            }
        }

        *children = out;
    }
}

fn stripws_default(tlist: &mut Node) {
    let Some(children) = tlist.children_mut() else {
        return;
    };
    let mut last_was_ws = false;
    let mut is_first = true;
    for tok in children.iter_mut() {
        let is_ws = tok.is_whitespace();
        if is_ws {
            if let Node::Token { value, .. } = tok {
                value.clear();
                if !last_was_ws && !is_first {
                    value.push(' ');
                }
            }
        }
        last_was_ws = is_ws;
        is_first = false;
    }
}

fn stripws_identifierlist(tlist: &mut Node) {
    if let Some(children) = tlist.children_mut() {
        let mut i = 0;
        while i + 1 < children.len() {
            if children[i].is_whitespace()
                && children[i + 1].matches_single(TokenKind::Punctuation, ",")
            {
                children.remove(i);
                continue;
            }
            i += 1;
        }
    }
    stripws_default(tlist);
}

fn stripws_parenthesis(tlist: &mut Node) {
    let valid_parens = {
        let c = tlist.children();
        c.len() >= 2
            && c[0].matches_single(TokenKind::Punctuation, "(")
            && c[c.len() - 1].matches_single(TokenKind::Punctuation, ")")
    };
    if !valid_parens {
        stripws_default(tlist);
        return;
    }

    if let Some(children) = tlist.children_mut() {
        while children.len() > 2 && children[1].is_whitespace() {
            children.remove(1);
        }
        while children.len() > 2 && children[children.len() - 2].is_whitespace() {
            let idx = children.len() - 2;
            children.remove(idx);
        }
        if children.len() >= 2 {
            let idx = children.len() - 2;
            if children[idx].is_group() {
                if let Some(inner) = children[idx].children_mut() {
                    while inner.last().is_some_and(Node::is_whitespace) {
                        inner.pop();
                    }
                }
            }
        }
    }
    stripws_default(tlist);
}

fn filter_strip_whitespace(tlist: &mut Node, depth: usize) {
    if let Some(children) = tlist.children_mut() {
        for child in children.iter_mut() {
            if child.is_group() {
                filter_strip_whitespace(child, depth + 1);
            }
        }
    }
    match tlist.group_kind() {
        Some(GroupKind::IdentifierList) => stripws_identifierlist(tlist),
        Some(GroupKind::Parenthesis) => stripws_parenthesis(tlist),
        _ => stripws_default(tlist),
    }
    if depth == 0 {
        if let Some(children) = tlist.children_mut() {
            if children.last().is_some_and(Node::is_whitespace) {
                children.pop();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// ReindentFilter
// ---------------------------------------------------------------------------

struct ReindentState {
    width: usize,
    indent_char: char,
    wrap_after: usize,
    comma_first: bool,
    indent_columns: bool,
    compact: bool,
    indent: isize,
    offset: isize,
    last_func_len: Option<usize>,
    last_stmt_ended_with_nl: Option<bool>,
}

impl ReindentState {
    fn new(opts: &FormatOptions) -> Self {
        Self {
            width: opts.indent_width,
            indent_char: opts.indent_char(),
            wrap_after: opts.wrap_after,
            comma_first: opts.comma_first,
            indent_columns: opts.indent_columns,
            compact: opts.compact,
            indent: if opts.indent_after_first { 1 } else { 0 },
            offset: 0,
            last_func_len: None,
            last_stmt_ended_with_nl: None,
        }
    }

    #[inline]
    fn leading_ws(&self) -> isize {
        self.offset + self.indent * (self.width as isize)
    }

    fn nl(&self, extra_offset: isize) -> Node {
        let count = (self.leading_ws() + extra_offset).max(0) as usize;
        let mut s = String::with_capacity(1 + count);
        s.push('\n');
        for _ in 0..count {
            s.push(self.indent_char);
        }
        Node::token(TokenKind::Whitespace, s)
    }

    /// Measure current line length immediately preceding `target_path` inside `root`.
    ///
    /// Mirrors `ReindentFilter._current_line_len` in O(current line length).
    fn current_line_len(root: &Node, target_path: &[usize]) -> usize {
        let mut slices: Vec<&[Node]> = Vec::with_capacity(target_path.len());
        let mut cur = root;
        for &idx in target_path {
            let children = cur.children();
            let capped = idx.min(children.len());
            slices.push(&children[..capped]);
            if idx < children.len() {
                cur = &children[idx];
            } else {
                break;
            }
        }

        let mut length = 0usize;
        for slice in slices.into_iter().rev() {
            let mut stack: Vec<&Node> = slice.iter().collect();
            while let Some(prev) = stack.pop() {
                match prev {
                    Node::Group { tokens, .. } => {
                        stack.extend(tokens.iter());
                    }
                    Node::Token { value, .. } => {
                        let size = value.chars().count();
                        if size == 0 {
                            continue;
                        }
                        let lines = py_splitlines(value);
                        if lines.len() == 1 && lines[0].chars().count() == size {
                            length += size;
                            continue;
                        }
                        let mut with_dot = String::with_capacity(value.len() + 1);
                        with_dot.push_str(value);
                        with_dot.push('.');
                        let lines2 = py_splitlines(&with_dot);
                        let tail = lines2
                            .last()
                            .map_or(0, |l| l.chars().count().saturating_sub(1))
                            + length;
                        if tail > 0 {
                            return tail;
                        }
                        if lines2.len() > 2 {
                            return lines2[lines2.len() - 2].chars().count();
                        }
                        length = lines2.first().map_or(0, |l| l.chars().count());
                    }
                }
            }
        }
        length
    }

    fn get_offset(&self, root: &Node, target_path: &[usize]) -> isize {
        let cur_len = Self::current_line_len(root, target_path) as isize;
        let lead = self.leading_ws().max(0);
        cur_len - lead
    }

    /// Find path to first leaf inside node at `base_path`, returning full index path.
    fn first_leaf_path(root: &Node, base_path: &[usize]) -> Vec<usize> {
        let mut path = base_path.to_vec();
        let mut cur = node_at(root, &path);
        while let Some(Node::Group { tokens, .. }) = cur {
            if tokens.is_empty() {
                break;
            }
            path.push(0);
            cur = tokens.first();
        }
        path
    }

    fn matches_reindent_split_kw(node: &Node) -> bool {
        let Some(kind) = node.token_kind() else {
            return false;
        };
        if kind != TokenKind::Keyword {
            return false;
        }
        let val = node.as_token_value().unwrap_or("");
        let up = val.to_ascii_uppercase();
        up.contains("FROM")
            || up.ends_with("STRAIGHT_JOIN")
            || up.ends_with("JOIN")
            || up.contains("AND")
            || up.contains("OR")
            || up.contains("GROUP BY")
            || up.contains("ORDER BY")
            || up.contains("UNION")
            || up.contains("VALUES")
            || up.contains("SET")
            || up.contains("BETWEEN")
            || up.contains("EXCEPT")
            || up.contains("HAVING")
            || up.contains("LIMIT")
    }

    fn next_split_token(tokens: &[Node], after: Option<usize>) -> Option<usize> {
        let mut tidx = token_next_by(tokens, after, Self::matches_reindent_split_kw)?;
        if tokens[tidx].normalized_eq("BETWEEN") {
            tidx = Self::next_split_token(tokens, Some(tidx))?;
            if tokens[tidx].normalized_eq("AND") {
                tidx = Self::next_split_token(tokens, Some(tidx))?;
            }
        }
        Some(tidx)
    }

    fn split_kwds(&self, root: &mut Node, path: &[usize]) {
        let mut after: Option<usize> = None;
        loop {
            let tidx = {
                let Some(tlist) = node_at(root, path) else {
                    return;
                };
                match Self::next_split_token(tlist.children(), after) {
                    Some(i) => i,
                    None => break,
                }
            };

            let Some(tlist) = node_at_mut(root, path) else {
                return;
            };
            let prev_idx = token_prev_ws(tlist.children(), tidx, false);
            let prev_ends_nl = prev_idx.is_some_and(|p| tlist.children()[p].ends_with_line_break());

            let mut cur_tidx = tidx;
            if let Some(p) = prev_idx {
                if tlist.children()[p].is_whitespace() {
                    if let Some(children) = tlist.children_mut() {
                        children.remove(p);
                    }
                    cur_tidx -= 1;
                }
            }
            if !prev_ends_nl {
                let nl_tok = self.nl(0);
                if let Some(children) = tlist.children_mut() {
                    children.insert(cur_tidx, nl_tok);
                }
                cur_tidx += 1;
            }
            after = Some(cur_tidx);
        }
    }

    fn split_statements(&self, root: &mut Node, path: &[usize]) {
        let is_dml_ddl = |t: &Node| {
            matches!(
                t.token_kind(),
                Some(TokenKind::KeywordDml | TokenKind::KeywordDdl)
            )
        };
        let mut after: Option<usize> = None;
        loop {
            let tidx = {
                let Some(tlist) = node_at(root, path) else {
                    return;
                };
                match token_next_by(tlist.children(), after, is_dml_ddl) {
                    Some(i) => i,
                    None => break,
                }
            };

            let Some(tlist) = node_at_mut(root, path) else {
                return;
            };
            let prev_idx = token_prev_ws(tlist.children(), tidx, false);
            let mut cur_tidx = tidx;
            if let Some(p) = prev_idx {
                if tlist.children()[p].is_whitespace() {
                    if let Some(children) = tlist.children_mut() {
                        children.remove(p);
                    }
                    cur_tidx -= 1;
                }
            }
            if prev_idx.is_some() {
                let nl_tok = self.nl(0);
                if let Some(children) = tlist.children_mut() {
                    children.insert(cur_tidx, nl_tok);
                }
                cur_tidx += 1;
            }
            after = Some(cur_tidx);
        }
    }

    fn process_default(
        &mut self,
        root: &mut Node,
        path: &mut Vec<usize>,
        ancestors: &mut Vec<GroupKind>,
        stmts: bool,
    ) {
        if stmts {
            self.split_statements(root, path);
        }
        self.split_kwds(root, path);

        let mut i = 0usize;
        loop {
            let is_grp = {
                let Some(tlist) = node_at(root, path) else {
                    return;
                };
                if i >= tlist.children().len() {
                    break;
                }
                tlist.children()[i].is_group()
            };
            if is_grp {
                path.push(i);
                self.process_node(root, path, ancestors);
                path.pop();
            }
            i += 1;
        }
    }

    fn process_where(
        &mut self,
        root: &mut Node,
        path: &mut Vec<usize>,
        ancestors: &mut Vec<GroupKind>,
    ) {
        let tidx = {
            let Some(tlist) = node_at(root, path) else {
                return;
            };
            token_next_by(tlist.children(), None, |t| {
                t.matches_single(TokenKind::Keyword, "WHERE")
            })
        };
        let Some(idx) = tidx else {
            return;
        };
        let nl_tok = self.nl(0);
        if let Some(tlist) = node_at_mut(root, path) {
            if let Some(children) = tlist.children_mut() {
                children.insert(idx, nl_tok);
            }
        }
        self.indent += 1;
        self.process_default(root, path, ancestors, true);
        self.indent -= 1;
    }

    fn process_parenthesis(
        &mut self,
        root: &mut Node,
        path: &mut Vec<usize>,
        ancestors: &mut Vec<GroupKind>,
    ) {
        let (is_dml_ddl, first_idx) = {
            let Some(tlist) = node_at(root, path) else {
                return;
            };
            let has_dml = token_next_by(tlist.children(), None, |t| {
                matches!(
                    t.token_kind(),
                    Some(TokenKind::KeywordDml | TokenKind::KeywordDdl)
                )
            })
            .is_some();
            let fidx = token_next_by(tlist.children(), None, |t| {
                t.matches_single(TokenKind::Punctuation, "(")
            });
            (has_dml, fidx)
        };
        let Some(mut fidx) = first_idx else {
            return;
        };

        let ind_delta = if is_dml_ddl { 1 } else { 0 };
        self.indent += ind_delta;
        if is_dml_ddl {
            let nl_tok = self.nl(0);
            if let Some(tlist) = node_at_mut(root, path) {
                if let Some(children) = tlist.children_mut() {
                    children.insert(0, nl_tok);
                }
            }
            fidx += 1;
        }

        path.push(fidx);
        let off_delta = self.get_offset(root, path) + 1;
        path.pop();

        self.offset += off_delta;
        self.process_default(root, path, ancestors, !is_dml_ddl);
        self.offset -= off_delta;
        self.indent -= ind_delta;
    }

    fn process_function(
        &mut self,
        root: &mut Node,
        path: &mut Vec<usize>,
        ancestors: &mut Vec<GroupKind>,
    ) {
        if let Some(tlist) = node_at(root, path) {
            if let Some(first) = tlist.children().first() {
                self.last_func_len = Some(first.char_len());
            }
        }
        self.process_default(root, path, ancestors, true);
    }

    fn process_identifierlist(
        &mut self,
        root: &mut Node,
        path: &mut Vec<usize>,
        ancestors: &mut Vec<GroupKind>,
    ) {
        let ident_indices: Vec<usize> = {
            let Some(tlist) = node_at(root, path) else {
                return;
            };
            tlist
                .children()
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    !(t.is_whitespace() || t.matches_single(TokenKind::Punctuation, ","))
                })
                .map(|(i, _)| i)
                .collect()
        };
        if ident_indices.is_empty() {
            self.process_default(root, path, ancestors, true);
            return;
        }

        let (num_offset, start_ident_pos) = if self.indent_columns {
            let off = if self.indent_char == '\t' {
                1isize
            } else {
                self.width as isize
            };
            (off, 0usize)
        } else {
            path.push(ident_indices[0]);
            let first_leaf = Self::first_leaf_path(root, path);
            let off = if self.indent_char == '\t' {
                1isize
            } else {
                self.get_offset(root, &first_leaf)
            };
            path.pop();
            (off, 1usize)
        };

        let within_func_or_values = ancestors
            .iter()
            .any(|&k| k == GroupKind::Function || k == GroupKind::Values);

        if !within_func_or_values {
            self.offset += num_offset;
            let mut position: isize = 0;
            let mut shift: usize = 0;
            for &orig_idx in &ident_indices[start_ident_pos..] {
                let mut cur_idx = orig_idx + shift;
                let tok_len = {
                    let Some(tlist) = node_at(root, path) else {
                        break;
                    };
                    tlist.children()[cur_idx].char_len() as isize
                };
                position += tok_len + 1;
                if position > (self.wrap_after as isize - self.offset) {
                    let mut adjust: isize = 0;
                    if self.comma_first {
                        adjust = -2;
                        let comma_idx = {
                            let Some(tlist) = node_at(root, path) else {
                                break;
                            };
                            token_prev_ws(tlist.children(), cur_idx, true)
                        };
                        let Some(cidx) = comma_idx else {
                            continue;
                        };
                        cur_idx = cidx;
                    }
                    let nl_tok = self.nl(adjust);
                    if let Some(tlist) = node_at_mut(root, path) {
                        if let Some(children) = tlist.children_mut() {
                            children.insert(cur_idx, nl_tok);
                        }
                    }
                    shift += 1;
                    cur_idx += 1;
                    if self.comma_first {
                        let need_space = {
                            let Some(tlist) = node_at(root, path) else {
                                break;
                            };
                            token_next_ws(tlist.children(), Some(cur_idx), false).is_some_and(
                                |ws_idx| {
                                    tlist.children()[ws_idx].token_kind()
                                        != Some(TokenKind::Whitespace)
                                },
                            )
                        };
                        if need_space {
                            let insert_pos = {
                                let Some(tlist) = node_at(root, path) else {
                                    break;
                                };
                                token_next_ws(tlist.children(), Some(cur_idx), true)
                            };
                            if let Some(tlist) = node_at_mut(root, path) {
                                if let Some(children) = tlist.children_mut() {
                                    let ws = Node::token(TokenKind::Whitespace, " ");
                                    match insert_pos {
                                        Some(p) => children.insert(p, ws),
                                        None => children.push(ws),
                                    }
                                }
                            }
                            shift += 1;
                        }
                    }
                    position = 0;
                }
            }
            self.offset -= num_offset;
        } else {
            // Ensure whitespace after commas inside Function/Values.
            if let Some(tlist) = node_at_mut(root, path) {
                if let Some(children) = tlist.children_mut() {
                    let mut i = 0;
                    while i < children.len() {
                        if children[i].as_token_value() == Some(",") {
                            if let Some(next_idx) = token_next_ws(children, Some(i), false) {
                                if !children[next_idx].is_whitespace() {
                                    let ins = token_next_ws(children, Some(i), true);
                                    let ws = Node::token(TokenKind::Whitespace, " ");
                                    match ins {
                                        Some(p) => children.insert(p, ws),
                                        None => children.push(ws),
                                    }
                                }
                            }
                        }
                        i += 1;
                    }
                }
            }

            // Recompute identifier indices after comma spacing insertions.
            let idents: Vec<usize> = {
                let Some(tlist) = node_at(root, path) else {
                    return;
                };
                let all: Vec<usize> = tlist
                    .children()
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        !(t.is_whitespace() || t.matches_single(TokenKind::Punctuation, ","))
                    })
                    .map(|(i, _)| i)
                    .collect();
                if start_ident_pos < all.len() {
                    all[start_ident_pos..].to_vec()
                } else {
                    Vec::new()
                }
            };

            let end_at: isize = {
                let Some(tlist) = node_at(root, path) else {
                    return;
                };
                let sum: usize = idents
                    .iter()
                    .map(|&i| tlist.children()[i].char_len() + 1)
                    .sum();
                self.offset + sum as isize
            };

            let mut adjusted_offset: isize = 0;
            if self.wrap_after > 0
                && end_at > (self.wrap_after as isize - self.offset)
                && self.last_func_len.is_some()
            {
                adjusted_offset = -(self.last_func_len.unwrap_or(0) as isize) - 1;
            }

            self.offset += adjusted_offset;
            self.indent += 1;

            let mut shift = 0usize;
            if adjusted_offset < 0 && !idents.is_empty() {
                let nl_tok = self.nl(0);
                if let Some(tlist) = node_at_mut(root, path) {
                    if let Some(children) = tlist.children_mut() {
                        children.insert(idents[0], nl_tok);
                    }
                }
                shift += 1;
            }

            let mut position: isize = 0;
            for &orig_idx in &idents {
                let cur_idx = orig_idx + shift;
                let tok_len = {
                    let Some(tlist) = node_at(root, path) else {
                        break;
                    };
                    tlist.children()[cur_idx].char_len() as isize
                };
                position += tok_len + 1;
                if self.wrap_after > 0 && position > (self.wrap_after as isize - self.offset) {
                    let nl_tok = self.nl(0);
                    if let Some(tlist) = node_at_mut(root, path) {
                        if let Some(children) = tlist.children_mut() {
                            children.insert(cur_idx, nl_tok);
                        }
                    }
                    shift += 1;
                    position = 0;
                }
            }

            self.indent -= 1;
            self.offset -= adjusted_offset;
        }

        self.process_default(root, path, ancestors, true);
    }

    fn process_case(
        &mut self,
        root: &mut Node,
        path: &mut Vec<usize>,
        ancestors: &mut Vec<GroupKind>,
    ) {
        // Replicate `Case.get_cases(skip_ws=False)` returning index lists (Option<Vec<usize>>, Vec<usize>).
        let cases: Vec<(Option<Vec<usize>>, Vec<usize>)> = {
            let Some(tlist) = node_at(root, path) else {
                return;
            };
            get_case_indices(tlist.children(), false)
        };
        if cases.is_empty() {
            return;
        }
        let Some(first_cond) = cases[0].0.as_ref().and_then(|v| v.first().copied()) else {
            return;
        };

        path.push(0);
        let case_off = self.get_offset(root, path);
        path.pop();
        self.offset += case_off;

        path.push(first_cond);
        let first_leaf = Self::first_leaf_path(root, path);
        let first_off = self.get_offset(root, &first_leaf);
        path.pop();
        self.offset += first_off;

        let mut shift = 0usize;
        for (cond, value) in cases.iter().skip(1) {
            let (cond_len, val_len) = {
                let Some(tlist) = node_at(root, path) else {
                    break;
                };
                let cl: usize = cond.as_ref().map_or(0, |v| {
                    v.iter()
                        .map(|&i| tlist.children()[i + shift].char_len())
                        .sum()
                });
                let vl: usize = value
                    .iter()
                    .map(|&i| tlist.children()[i + shift].char_len())
                    .sum();
                (cl, vl)
            };
            let end_pos = self.offset + 1 + cond_len as isize + val_len as isize;
            if !self.compact && end_pos > self.wrap_after as isize {
                let target_orig = match cond {
                    None => value.first().copied(),
                    Some(c) => c.first().copied(),
                };
                if let Some(orig) = target_orig {
                    let nl_tok = self.nl(0);
                    if let Some(tlist) = node_at_mut(root, path) {
                        if let Some(children) = tlist.children_mut() {
                            children.insert(orig + shift, nl_tok);
                        }
                    }
                    shift += 1;
                }
            }
        }

        self.offset += 5; // len("WHEN ")
        self.process_default(root, path, ancestors, true);
        self.offset -= 5;
        self.offset -= first_off;

        let end_idx = {
            let Some(tlist) = node_at(root, path) else {
                self.offset -= case_off;
                return;
            };
            token_next_by(tlist.children(), None, |t| {
                t.matches_single(TokenKind::Keyword, "END")
            })
        };
        if let Some(eidx) = end_idx {
            if !self.compact {
                let nl_tok = self.nl(0);
                if let Some(tlist) = node_at_mut(root, path) {
                    if let Some(children) = tlist.children_mut() {
                        children.insert(eidx, nl_tok);
                    }
                }
            }
        }
        self.offset -= case_off;
    }

    fn process_values(&mut self, root: &mut Node, path: &mut Vec<usize>) {
        let nl0 = self.nl(0);
        if let Some(tlist) = node_at_mut(root, path) {
            if let Some(children) = tlist.children_mut() {
                children.insert(0, nl0);
            }
        }

        let mut tidx = {
            let Some(tlist) = node_at(root, path) else {
                return;
            };
            token_next_by(tlist.children(), None, |t| {
                t.group_kind() == Some(GroupKind::Parenthesis)
            })
        };
        let first_token_idx = tidx;

        while let Some(cur_tidx) = tidx {
            let p_idx = {
                let Some(tlist) = node_at(root, path) else {
                    break;
                };
                token_next_by(tlist.children(), Some(cur_tidx), |t| {
                    t.matches_single(TokenKind::Punctuation, ",")
                })
            };
            if let Some(ptidx) = p_idx {
                if self.comma_first {
                    let fidx = first_token_idx.unwrap_or(cur_tidx);
                    path.push(fidx);
                    let off = self.get_offset(root, path) - 2;
                    path.pop();
                    let nl_tok = self.nl(off);
                    if let Some(tlist) = node_at_mut(root, path) {
                        if let Some(children) = tlist.children_mut() {
                            children.insert(ptidx, nl_tok);
                        }
                    }
                } else {
                    path.push(cur_tidx);
                    let off = self.get_offset(root, path);
                    path.pop();
                    let nl_tok = self.nl(off);
                    let ins = {
                        let Some(tlist) = node_at(root, path) else {
                            break;
                        };
                        token_next_ws(tlist.children(), Some(ptidx), true)
                    };
                    if let Some(tlist) = node_at_mut(root, path) {
                        if let Some(children) = tlist.children_mut() {
                            match ins {
                                Some(p) => children.insert(p, nl_tok),
                                None => children.push(nl_tok),
                            }
                        }
                    }
                }
            }
            tidx = {
                let Some(tlist) = node_at(root, path) else {
                    break;
                };
                token_next_by(tlist.children(), Some(cur_tidx), |t| {
                    t.group_kind() == Some(GroupKind::Parenthesis)
                })
            };
        }
    }

    fn process_node(
        &mut self,
        root: &mut Node,
        path: &mut Vec<usize>,
        ancestors: &mut Vec<GroupKind>,
    ) {
        let kind = match node_at(root, path).and_then(Node::group_kind) {
            Some(k) => k,
            None => return,
        };
        ancestors.push(kind);
        match kind {
            GroupKind::Where => self.process_where(root, path, ancestors),
            GroupKind::Parenthesis => self.process_parenthesis(root, path, ancestors),
            GroupKind::Function => self.process_function(root, path, ancestors),
            GroupKind::IdentifierList => self.process_identifierlist(root, path, ancestors),
            GroupKind::Case => self.process_case(root, path, ancestors),
            GroupKind::Values => self.process_values(root, path),
            _ => self.process_default(root, path, ancestors, true),
        }
        ancestors.pop();
    }

    fn process_statement(&mut self, stmt: &mut Node) {
        let mut path = Vec::new();
        let mut ancestors = Vec::new();
        self.process_node(stmt, &mut path, &mut ancestors);

        if let Some(prev_ended_nl) = self.last_stmt_ended_with_nl {
            let nl = if prev_ended_nl { "\n" } else { "\n\n" };
            if let Some(children) = stmt.children_mut() {
                children.insert(0, Node::token(TokenKind::Whitespace, nl));
            }
        }
        self.last_stmt_ended_with_nl = Some(stmt.to_sql_string().ends_with('\n'));
    }
}

fn node_at<'a>(mut cur: &'a Node, path: &[usize]) -> Option<&'a Node> {
    for &idx in path {
        cur = cur.children().get(idx)?;
    }
    Some(cur)
}

fn node_at_mut<'a>(mut cur: &'a mut Node, path: &[usize]) -> Option<&'a mut Node> {
    for &idx in path {
        cur = cur.children_mut()?.get_mut(idx)?;
    }
    Some(cur)
}

/// Mirror `sqlparse.sql.Case.get_cases(skip_ws)` returning index lists in `Case.tokens`.
fn get_case_indices(tokens: &[Node], skip_ws: bool) -> Vec<(Option<Vec<usize>>, Vec<usize>)> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mode {
        Condition,
        Value,
        Done,
    }
    let mut ret: Vec<(Option<Vec<usize>>, Vec<usize>)> = Vec::new();
    let mut mode = Mode::Condition;

    for (idx, tok) in tokens.iter().enumerate() {
        if tok.matches_single(TokenKind::Keyword, "CASE")
            || (skip_ws && tok.token_kind().is_some_and(TokenKind::is_whitespace))
        {
            continue;
        } else if tok.matches_single(TokenKind::Keyword, "WHEN") {
            ret.push((Some(Vec::new()), Vec::new()));
            mode = Mode::Condition;
        } else if tok.matches_single(TokenKind::Keyword, "THEN") {
            mode = Mode::Value;
        } else if tok.matches_single(TokenKind::Keyword, "ELSE") {
            ret.push((None, Vec::new()));
            mode = Mode::Value;
        } else if tok.matches_single(TokenKind::Keyword, "END") {
            mode = Mode::Done;
        }

        if mode != Mode::Done && ret.is_empty() {
            ret.push((Some(Vec::new()), Vec::new()));
        }

        if let Some(last) = ret.last_mut() {
            match mode {
                Mode::Condition => {
                    if let Some(ref mut cond) = last.0 {
                        cond.push(idx);
                    }
                }
                Mode::Value => {
                    last.1.push(idx);
                }
                Mode::Done => {}
            }
        }
    }

    ret
}

// ---------------------------------------------------------------------------
// AlignedIndentFilter
// ---------------------------------------------------------------------------

struct AlignedIndentState {
    indent_char: char,
    offset: isize,
    indent: isize,
    max_kwd_len: isize,
}

impl AlignedIndentState {
    fn new(opts: &FormatOptions) -> Self {
        Self {
            indent_char: opts.indent_char(),
            offset: 0,
            indent: 0,
            max_kwd_len: 6, // len("select")
        }
    }

    fn nl_int(&self, offset: isize) -> Node {
        let ind = self.indent * (2 + self.max_kwd_len);
        let count = (self.max_kwd_len + offset + ind + self.offset).max(0) as usize;
        let mut s = String::with_capacity(1 + count);
        s.push('\n');
        for _ in 0..count {
            s.push(self.indent_char);
        }
        Node::token(TokenKind::Whitespace, s)
    }

    fn nl_str(&self, word: &str) -> Node {
        self.nl_int(-(word.chars().count() as isize))
    }

    fn is_join_word(val_upper: &str) -> bool {
        // Matches `((LEFT\s+|RIGHT\s+|FULL\s+)?(INNER\s+|OUTER\s+|STRAIGHT\s+)?|(CROSS\s+|NATURAL\s+)?)?JOIN\b`
        if let Some(idx) = val_upper.find("JOIN") {
            let after = idx + 4;
            let bytes = val_upper.as_bytes();
            return after == bytes.len()
                || !(bytes[after].is_ascii_alphanumeric() || bytes[after] == b'_');
        }
        false
    }

    fn is_by_word(val_upper: &str) -> bool {
        for prefix in ["GROUP", "ORDER"] {
            if let Some(idx) = val_upper.find(prefix) {
                let rest = &val_upper[idx + prefix.len()..];
                let trimmed = rest.trim_start();
                if trimmed.len() < rest.len() && trimmed.starts_with("BY") {
                    let after = &trimmed[2..];
                    if after.is_empty()
                        || !after
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_alphanumeric() || c == '_')
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn matches_aligned_split_kw(node: &Node) -> bool {
        if node.token_kind() != Some(TokenKind::Keyword) {
            return false;
        }
        let up = node.as_token_value().unwrap_or("").to_ascii_uppercase();
        up.contains("FROM")
            || Self::is_join_word(&up)
            || up.contains("ON")
            || Self::is_by_word(&up)
            || up.contains("WHERE")
            || up.contains("AND")
            || up.contains("OR")
            || up.contains("HAVING")
            || up.contains("LIMIT")
            || up.contains("UNION")
            || up.contains("VALUES")
            || up.contains("SET")
            || up.contains("BETWEEN")
            || up.contains("EXCEPT")
    }

    fn next_token(tokens: &[Node], after: Option<usize>) -> Option<usize> {
        let mut tidx = token_next_by(tokens, after, Self::matches_aligned_split_kw)?;
        if tokens[tidx].normalized_eq("BETWEEN") {
            tidx = Self::next_token(tokens, Some(tidx))?;
            if tokens[tidx].normalized_eq("AND") {
                tidx = Self::next_token(tokens, Some(tidx))?;
            }
        }
        Some(tidx)
    }

    fn split_kwds(&self, tlist: &mut Node) {
        let mut after: Option<usize> = None;
        while let Some(tidx) = Self::next_token(tlist.children(), after) {
            let indent_str = {
                let tok = &tlist.children()[tidx];
                let val = tok.to_sql_string();
                let up = val.to_ascii_uppercase();
                if Self::is_join_word(&up) || Self::is_by_word(&up) {
                    val.split_whitespace().next().unwrap_or("").to_string()
                } else {
                    val
                }
            };
            let nl_tok = self.nl_str(&indent_str);
            if let Some(children) = tlist.children_mut() {
                children.insert(tidx, nl_tok);
            }
            after = Some(tidx + 1);
        }
    }

    fn process_default(&mut self, tlist: &mut Node) {
        self.split_kwds(tlist);
        let mut i = 0usize;
        while i < tlist.children().len() {
            if tlist.children()[i].is_group() {
                let prev_is_by = token_prev_ws(tlist.children(), i, true).is_some_and(|p| {
                    let tok = &tlist.children()[p];
                    tok.token_kind() == Some(TokenKind::Keyword)
                        && Self::is_by_word(
                            &tok.as_token_value().unwrap_or("").to_ascii_uppercase(),
                        )
                });
                let off = if prev_is_by { 3 } else { 0 };
                self.offset += off;
                if let Some(children) = tlist.children_mut() {
                    self.process(&mut children[i]);
                }
                self.offset -= off;
            }
            i += 1;
        }
    }

    fn process_statement(&mut self, tlist: &mut Node) {
        if self.indent == 0 && tlist.children().first().is_some_and(Node::is_whitespace) {
            if let Some(children) = tlist.children_mut() {
                children.remove(0);
            }
        }
        self.process_default(tlist);
    }

    fn process_parenthesis(&mut self, tlist: &mut Node) {
        let has_select = token_next_by(tlist.children(), None, |t| {
            t.matches_single(TokenKind::KeywordDml, "SELECT")
        })
        .is_some();
        if has_select {
            self.indent += 1;
            let nl_sel = self.nl_str("SELECT");
            let ins = token_next_ws(tlist.children(), Some(0), true);
            if let Some(children) = tlist.children_mut() {
                match ins {
                    Some(p) => children.insert(p, nl_sel),
                    None => children.push(nl_sel),
                }
            }
            self.process_default(tlist);
            self.indent -= 1;

            let nl_end = self.nl_int(1);
            if let Some(children) = tlist.children_mut() {
                if !children.is_empty() {
                    let last = children.len() - 1;
                    children.insert(last, nl_end);
                }
            }
        }
    }

    fn process_identifierlist(&mut self, tlist: &mut Node) {
        let idents: Vec<usize> = tlist
            .children()
            .iter()
            .enumerate()
            .filter(|(_, t)| !(t.is_whitespace() || t.matches_single(TokenKind::Punctuation, ",")))
            .map(|(i, _)| i)
            .collect();
        for (shift, &orig_idx) in idents.iter().skip(1).enumerate() {
            let nl_tok = self.nl_int(1);
            if let Some(children) = tlist.children_mut() {
                children.insert(orig_idx + shift, nl_tok);
            }
        }
        self.process_default(tlist);
    }

    fn process_case(&mut self, tlist: &mut Node) {
        let offset_base: isize = 10; // len("case ") + len("when ")
        let mut cases = get_case_indices(tlist.children(), true);
        if let Some(end_idx) = token_next_by(tlist.children(), None, |t| {
            t.matches_single(TokenKind::Keyword, "END")
        }) {
            cases.push((None, vec![end_idx]));
        }

        let cond_widths: Vec<usize> = cases
            .iter()
            .map(|(cond, _)| match cond {
                None => 0,
                Some(indices) => {
                    let parts: Vec<String> = indices
                        .iter()
                        .map(|&i| tlist.children()[i].to_sql_string())
                        .collect();
                    parts.join(" ").chars().count()
                }
            })
            .collect();
        let max_cond_width = cond_widths.iter().copied().max().unwrap_or(0);

        let mut shift = 0usize;
        for (i, (cond, value)) in cases.iter().enumerate() {
            let stmt_orig = match cond {
                Some(c) => c.first().copied(),
                None => value.first().copied(),
            };
            if i > 0 {
                if let Some(orig) = stmt_orig {
                    let stmt_len = tlist.children()[orig + shift].char_len() as isize;
                    let nl_tok = self.nl_int(offset_base - stmt_len);
                    if let Some(children) = tlist.children_mut() {
                        children.insert(orig + shift, nl_tok);
                    }
                    shift += 1;
                }
            }
            if let Some(c) = cond {
                if let Some(&last_orig) = c.last() {
                    let pad = max_cond_width.saturating_sub(cond_widths[i]);
                    let ws_str: String = std::iter::repeat_n(self.indent_char, pad).collect();
                    let ws = Node::token(TokenKind::Whitespace, ws_str);
                    let cur_last = last_orig + shift;
                    let ins = token_next_ws(tlist.children(), Some(cur_last), true);
                    if let Some(children) = tlist.children_mut() {
                        match ins {
                            Some(p) => children.insert(p, ws),
                            None => children.push(ws),
                        }
                    }
                    shift += 1;
                }
            }
        }
    }

    fn process(&mut self, tlist: &mut Node) {
        match tlist.group_kind() {
            Some(GroupKind::Statement) => self.process_statement(tlist),
            Some(GroupKind::Parenthesis) => self.process_parenthesis(tlist),
            Some(GroupKind::IdentifierList) => self.process_identifierlist(tlist),
            Some(GroupKind::Case) => self.process_case(tlist),
            _ => self.process_default(tlist),
        }
    }
}

// ---------------------------------------------------------------------------
// OutputPythonFilter / OutputPHPFilter / SerializerUnicode
// ---------------------------------------------------------------------------

fn flatten_leaf_tokens<'a>(node: &'a Node, out: &mut Vec<(TokenKind, &'a str)>) {
    match node {
        Node::Token { kind, value } => out.push((*kind, value.as_str())),
        Node::Group { tokens, .. } => {
            for t in tokens {
                flatten_leaf_tokens(t, out);
            }
        }
    }
}

fn format_output_python(stmt: &Node, count: usize) -> String {
    let varname = if count > 1 {
        format!("sql{count}")
    } else {
        "sql".to_string()
    };
    let raw = stmt.to_sql_string();
    let has_nl = py_splitlines(raw.trim()).len() > 1;

    let mut out = String::with_capacity(raw.len() + 32);
    if count > 1 {
        out.push('\n');
    }
    out.push_str(&varname);
    out.push_str(" = ");
    if has_nl {
        out.push('(');
    }
    out.push('\'');

    // Note: upstream OutputPythonFilter iterates `stmt.tokens` (top-level tokens/groups),
    // checking `token.is_whitespace and '\n' in token.value`.
    for tok in stmt.children() {
        if tok.is_whitespace() {
            let val = tok.as_token_value().unwrap_or("");
            if let Some((_, after_lb)) = val.split_once('\n') {
                out.push_str(" '\n");
                for _ in 0..(varname.len() + 4) {
                    out.push(' ');
                }
                out.push('\'');
                if !after_lb.is_empty() {
                    out.push_str(after_lb);
                }
                continue;
            }
        }
        let s = tok.to_sql_string();
        for ch in s.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '\'' => out.push_str("\\'"),
                _ => out.push(ch),
            }
        }
    }

    out.push('\'');
    if has_nl {
        out.push(')');
    }
    out
}

fn format_output_php(stmt: &Node, count: usize) -> String {
    let varname = if count > 1 {
        format!("$sql{count}")
    } else {
        "$sql".to_string()
    };
    let raw = stmt.to_sql_string();
    let has_nl = py_splitlines(raw.trim()).len() > 1;

    let mut out = String::with_capacity(raw.len() + 32);
    if count > 1 {
        out.push('\n');
    }
    out.push_str(&varname);
    out.push(' ');
    if has_nl {
        out.push(' ');
    }
    out.push_str("= \"");

    for tok in stmt.children() {
        if tok.is_whitespace() {
            let val = tok.as_token_value().unwrap_or("");
            if let Some((_, after_lb)) = val.split_once('\n') {
                out.push_str(" \";\n");
                out.push_str(&varname);
                out.push_str(" .= \"");
                if !after_lb.is_empty() {
                    out.push_str(after_lb);
                }
                continue;
            }
        }
        let s = tok.to_sql_string();
        // Escape backslashes, double quotes, and dollar signs (CVE-2026-59894, CVE-2026-112307).
        for ch in s.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '$' => out.push_str("\\$"),
                _ => out.push(ch),
            }
        }
    }

    out.push_str("\";");
    out
}

fn serialize_unicode(raw: &str) -> String {
    let lines = split_unquoted_newlines(raw);
    let mut out = String::with_capacity(raw.len());
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line.trim_end());
    }
    out
}

/// Format SQL end-to-end in pure Rust with zero Python AST allocations.
pub fn format_sql(
    text: &str,
    opts: &FormatOptions,
    limits: GroupingLimits,
) -> Result<String, ParseError> {
    let lexed = tokenize(text);
    if lexed.is_empty() {
        return Ok(String::new());
    }

    let mut tokens: Vec<(TokenKind, String)> = lexed
        .into_iter()
        .map(|t| (t.kind, t.value.to_string()))
        .collect();

    apply_token_filters(&mut tokens, opts);

    let ranges = split_token_ranges(&tokens, |(k, v)| (*k, v.as_str()));
    let needs_group = opts.needs_grouping();

    let mut reindent_state = if opts.reindent {
        Some(ReindentState::new(opts))
    } else {
        None
    };
    let mut aligned_state = if opts.reindent_aligned {
        Some(AlignedIndentState::new(opts))
    } else {
        None
    };

    let mut final_out = String::with_capacity(text.len());
    let mut stmt_count = 0usize;

    for (start, end) in ranges {
        stmt_count += 1;
        let nodes: Vec<Node> = tokens[start..end]
            .iter()
            .map(|(k, v)| Node::Token {
                kind: *k,
                value: v.clone(),
            })
            .collect();
        let mut stmt = Node::Group {
            kind: GroupKind::Statement,
            tokens: nodes,
        };

        if needs_group {
            group(&mut stmt, limits)?;
        }
        if opts.use_space_around_operators {
            filter_spaces_around_operators(&mut stmt);
        }
        if opts.strip_comments {
            filter_strip_comments(&mut stmt);
        }
        if opts.strip_whitespace || opts.reindent {
            filter_strip_whitespace(&mut stmt, 0);
        }
        if let Some(ref mut r) = reindent_state {
            r.process_statement(&mut stmt);
        }
        if let Some(ref mut a) = aligned_state {
            a.process(&mut stmt);
        }

        let rendered = match opts.output_format {
            Some(OutputFormat::Python) => format_output_python(&stmt, stmt_count),
            Some(OutputFormat::Php) => format_output_php(&stmt, stmt_count),
            _ => stmt.to_sql_string(),
        };

        // Note: `flatten_leaf_tokens` isn't needed here because `to_sql_string` flattens cleanly.
        let _ = flatten_leaf_tokens;
        final_out.push_str(&serialize_unicode(&rendered));
    }

    Ok(final_out)
}
