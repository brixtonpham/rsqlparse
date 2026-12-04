//! Pure-Rust O(n) stack-based SQL statement splitter.
//!
//! Matches `sqlparse.engine.statement_splitter.StatementSplitter` semantics.

use crate::lexer::{tokenize, LexToken};
use crate::tokens::TokenKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockKind {
    Declare,
    Begin,
    For,
    While,
    Loop,
    If,
    Case,
}

#[derive(Default)]
struct SplitterState {
    block_stack: Vec<BlockKind>,
    parenthesis_level: usize,
    unconfirmed_start: Option<BlockKind>,
    is_create: bool,
    seen_begin: bool,
    consume_ws: bool,
    level: i64,
}

impl SplitterState {
    fn reset(&mut self) {
        self.block_stack.clear();
        self.parenthesis_level = 0;
        self.unconfirmed_start = None;
        self.is_create = false;
        self.seen_begin = false;
        self.consume_ws = false;
        self.level = 0;
    }

    fn handle_nested_block(&mut self, unified: &str) -> Option<i64> {
        match unified {
            "FOR" => {
                self.unconfirmed_start = Some(BlockKind::For);
                Some(0)
            }
            "WHILE" => {
                self.unconfirmed_start = Some(BlockKind::While);
                Some(0)
            }
            "LOOP" | "DO" => {
                if matches!(
                    self.unconfirmed_start,
                    Some(BlockKind::For | BlockKind::While)
                ) {
                    if let Some(kind) = self.unconfirmed_start.take() {
                        self.block_stack.push(kind);
                    }
                    return Some(1);
                }
                if unified == "LOOP" {
                    self.block_stack.push(BlockKind::Loop);
                    return Some(1);
                }
                None
            }
            "IF" => {
                self.block_stack.push(BlockKind::If);
                Some(1)
            }
            "CASE" => {
                self.block_stack.push(BlockKind::Case);
                Some(1)
            }
            _ => None,
        }
    }

    fn handle_closing_keyword(&mut self, unified: &str) -> i64 {
        match unified {
            "END IF" => {
                if self.block_stack.last() == Some(&BlockKind::If) {
                    self.block_stack.pop();
                    return -1;
                }
            }
            "END FOR" => {
                if self.block_stack.last() == Some(&BlockKind::For) {
                    self.block_stack.pop();
                    return -1;
                }
            }
            "END WHILE" => {
                if self.block_stack.last() == Some(&BlockKind::While) {
                    self.block_stack.pop();
                    return -1;
                }
            }
            "END LOOP" => {
                if matches!(
                    self.block_stack.last(),
                    Some(BlockKind::Loop | BlockKind::For | BlockKind::While)
                ) {
                    self.block_stack.pop();
                    return -1;
                }
            }
            "END CASE" => {
                if self.block_stack.last() == Some(&BlockKind::Case) {
                    self.block_stack.pop();
                    return -1;
                }
            }
            "END" => {
                self.block_stack.pop();
                return -1;
            }
            _ => {}
        }
        0
    }

    fn change_splitlevel(&mut self, kind: TokenKind, value: &str) -> i64 {
        if kind == TokenKind::Punctuation && value == ";" {
            self.unconfirmed_start = None;
            if self.seen_begin {
                self.seen_begin = false;
                if self.block_stack.last() == Some(&BlockKind::Begin) {
                    self.block_stack.pop();
                    return -1;
                }
            }
            return 0;
        }

        if kind == TokenKind::Punctuation && value == "(" {
            self.parenthesis_level += 1;
            return 1;
        }
        if kind == TokenKind::Punctuation && value == ")" {
            self.parenthesis_level = self.parenthesis_level.saturating_sub(1);
            return -1;
        }
        if !kind.is_keyword() {
            return 0;
        }

        let unified = value.to_ascii_uppercase();

        if kind == TokenKind::KeywordDdl && unified.starts_with("CREATE") {
            self.is_create = true;
            return 0;
        }

        if unified == "DECLARE" && self.is_create && self.block_stack.is_empty() {
            self.block_stack.push(BlockKind::Declare);
            return 1;
        }

        if unified == "BEGIN" {
            self.seen_begin = true;
            if self.block_stack.last() == Some(&BlockKind::Declare) {
                self.block_stack.pop();
                self.block_stack.push(BlockKind::Begin);
                return 0;
            }
            self.block_stack.push(BlockKind::Begin);
            return 1;
        }

        if self.seen_begin
            && matches!(kind, TokenKind::Keyword | TokenKind::Name)
            && matches!(
                unified.as_str(),
                "TRANSACTION"
                    | "WORK"
                    | "TRAN"
                    | "DISTRIBUTED"
                    | "DEFERRED"
                    | "IMMEDIATE"
                    | "EXCLUSIVE"
            )
        {
            self.seen_begin = false;
            if self.block_stack.last() == Some(&BlockKind::Begin) {
                self.block_stack.pop();
                return -1;
            }
            return 0;
        }

        if self.block_stack.contains(&BlockKind::Begin) {
            if let Some(res) = self.handle_nested_block(&unified) {
                return res;
            }
        }

        self.handle_closing_keyword(&unified)
    }

    #[inline]
    fn is_eos_token(kind: TokenKind) -> bool {
        // Exact match on Whitespace (excluding Newline) and CommentSingle.
        matches!(kind, TokenKind::Whitespace | TokenKind::CommentSingle)
    }
}

/// Split a token slice into `(start_idx, end_idx)` statement ranges.
pub fn split_token_ranges<T, F>(tokens: &[T], get_kv: F) -> Vec<(usize, usize)>
where
    F: Fn(&T) -> (TokenKind, &str),
{
    let mut state = SplitterState::default();
    let mut ranges = Vec::new();
    let mut stmt_start = 0usize;
    let mut has_non_ws = false;

    for (idx, tok) in tokens.iter().enumerate() {
        let (kind, value) = get_kv(tok);

        if state.consume_ws && !SplitterState::is_eos_token(kind) {
            if idx > stmt_start {
                ranges.push((stmt_start, idx));
            }
            state.reset();
            stmt_start = idx;
            has_non_ws = false;
        }

        state.level += state.change_splitlevel(kind, value);
        if !kind.is_whitespace() {
            has_non_ws = true;
        }

        if kind == TokenKind::Punctuation && value == ";" {
            state.seen_begin = false;
            if state.level <= 0 && !state.block_stack.contains(&BlockKind::Begin) {
                state.consume_ws = true;
            }
        } else if kind == TokenKind::Keyword && value.split_whitespace().next() == Some("GO") {
            state.consume_ws = true;
        } else if !matches!(
            kind,
            TokenKind::Whitespace
                | TokenKind::Newline
                | TokenKind::CommentSingle
                | TokenKind::CommentMultiline
        ) && !(kind == TokenKind::Keyword && value.eq_ignore_ascii_case("BEGIN"))
        {
            state.seen_begin = false;
        }
    }

    if tokens.len() > stmt_start && has_non_ws {
        ranges.push((stmt_start, tokens.len()));
    }

    ranges
}

/// Fast-path pure-Rust `split(sql, strip_semicolon=False)`.
///
/// Allocates zero AST nodes and returns trimmed statement strings directly.
pub fn split_sql(text: &str, strip_semicolon: bool) -> Vec<String> {
    let tokens: Vec<LexToken<'_>> = tokenize(text);
    if tokens.is_empty() {
        return Vec::new();
    }

    let ranges = split_token_ranges(&tokens, |t| (t.kind, t.value));
    let mut result = Vec::with_capacity(ranges.len());

    for (start, mut end) in ranges {
        if strip_semicolon {
            while end > start {
                let last = tokens[end - 1];
                if last.kind.is_whitespace() || last.value == ";" {
                    end -= 1;
                } else {
                    break;
                }
            }
        }

        if start == end {
            result.push(String::new());
            continue;
        }

        // Since tokens are contiguous slices of `text`, slice `text` directly!
        let base_ptr = text.as_ptr() as usize;
        let byte_start = tokens[start].value.as_ptr() as usize - base_ptr;
        let last_val = tokens[end - 1].value;
        let byte_end = (last_val.as_ptr() as usize - base_ptr) + last_val.len();
        result.push(text[byte_start..byte_end].trim().to_string());
    }

    result
}
