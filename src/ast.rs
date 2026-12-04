//! Pure-Rust SQL AST representation mirroring `sqlparse.sql`.

use crate::tokens::TokenKind;

/// Concrete `TokenList` subclass tags matching `sqlparse.sql.*`.
///
/// Discriminants are stable and mirrored in `python/rsqlparse/sql.py`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum GroupKind {
    TokenList = 0,
    Statement = 1,
    Identifier = 2,
    IdentifierList = 3,
    TypedLiteral = 4,
    Parenthesis = 5,
    SquareBrackets = 6,
    Assignment = 7,
    If = 8,
    For = 9,
    Comparison = 10,
    Comment = 11,
    Where = 12,
    Over = 13,
    Having = 14,
    Case = 15,
    Function = 16,
    Begin = 17,
    Operation = 18,
    Values = 19,
    Command = 20,
}

impl GroupKind {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn is_delimited(self) -> bool {
        matches!(
            self,
            Self::Parenthesis
                | Self::SquareBrackets
                | Self::Case
                | Self::If
                | Self::For
                | Self::Begin
        )
    }

    #[inline]
    pub const fn is_bracket_group(self) -> bool {
        matches!(self, Self::Parenthesis | Self::SquareBrackets)
    }
}

/// A SQL AST node: either a leaf token or a grouped token list.
#[derive(Debug, Clone)]
pub enum Node {
    Token { kind: TokenKind, value: String },
    Group { kind: GroupKind, tokens: Vec<Node> },
}

impl Node {
    #[inline]
    pub fn token(kind: TokenKind, value: impl Into<String>) -> Self {
        Self::Token {
            kind,
            value: value.into(),
        }
    }

    #[inline]
    pub fn group(kind: GroupKind, tokens: Vec<Node>) -> Self {
        Self::Group { kind, tokens }
    }

    #[inline]
    pub const fn is_group(&self) -> bool {
        matches!(self, Self::Group { .. })
    }

    #[inline]
    pub const fn token_kind(&self) -> Option<TokenKind> {
        match self {
            Self::Token { kind, .. } => Some(*kind),
            Self::Group { .. } => None,
        }
    }

    #[inline]
    pub const fn group_kind(&self) -> Option<GroupKind> {
        match self {
            Self::Group { kind, .. } => Some(*kind),
            Self::Token { .. } => None,
        }
    }

    #[inline]
    pub const fn is_whitespace(&self) -> bool {
        match self {
            Self::Token { kind, .. } => kind.is_whitespace(),
            Self::Group { .. } => false,
        }
    }

    #[inline]
    pub const fn is_newline(&self) -> bool {
        match self {
            Self::Token { kind, .. } => kind.is_newline(),
            Self::Group { .. } => false,
        }
    }

    #[inline]
    pub const fn is_keyword(&self) -> bool {
        match self {
            Self::Token { kind, .. } => kind.is_keyword(),
            Self::Group { .. } => false,
        }
    }

    #[inline]
    pub fn as_token_value(&self) -> Option<&str> {
        match self {
            Self::Token { value, .. } => Some(value.as_str()),
            Self::Group { .. } => None,
        }
    }

    #[inline]
    pub fn children(&self) -> &[Node] {
        match self {
            Self::Group { tokens, .. } => tokens,
            Self::Token { .. } => &[],
        }
    }

    #[inline]
    pub fn children_mut(&mut self) -> Option<&mut Vec<Node>> {
        match self {
            Self::Group { tokens, .. } => Some(tokens),
            Self::Token { .. } => None,
        }
    }

    /// Exact equivalent of `Token.match(ttype, value)` (single value, non-regex).
    #[inline]
    pub fn matches_single(&self, ttype: TokenKind, value: &str) -> bool {
        match self {
            Self::Token { kind, value: v } => {
                if *kind != ttype {
                    return false;
                }
                if kind.is_keyword() {
                    v.eq_ignore_ascii_case(value)
                } else {
                    v == value
                }
            }
            Self::Group { .. } => false,
        }
    }

    /// Exact equivalent of `Token.match(ttype, None)`.
    #[inline]
    pub fn matches_kind_only(&self, ttype: TokenKind) -> bool {
        matches!(self, Self::Token { kind, .. } if *kind == ttype)
    }

    /// Exact equivalent of `Token.match(ttype, values)` (list of values, non-regex).
    #[inline]
    pub fn matches_any(&self, ttype: TokenKind, values: &[&str]) -> bool {
        match self {
            Self::Token { kind, value: v } => {
                if *kind != ttype {
                    return false;
                }
                if kind.is_keyword() {
                    values.iter().any(|cand| v.eq_ignore_ascii_case(cand))
                } else {
                    values.iter().any(|cand| v == cand)
                }
            }
            Self::Group { .. } => false,
        }
    }

    /// Check if token has normalized value equal to `expected` (case-insensitive for keywords).
    #[inline]
    pub fn normalized_eq(&self, expected: &str) -> bool {
        match self {
            Self::Token { kind, value } => {
                if kind.is_keyword() {
                    value.eq_ignore_ascii_case(expected)
                } else {
                    value == expected
                }
            }
            Self::Group { .. } => false,
        }
    }

    /// Append the full textual representation of this node into `out`.
    pub fn write_to(&self, out: &mut String) {
        match self {
            Self::Token { value, .. } => out.push_str(value),
            Self::Group { tokens, .. } => {
                for tok in tokens {
                    tok.write_to(out);
                }
            }
        }
    }

    /// Materialize full string value of this node.
    pub fn to_sql_string(&self) -> String {
        let mut out = String::new();
        self.write_to(&mut out);
        out
    }

    /// Total Unicode scalar count (`len(str(node))` in Python).
    pub fn char_len(&self) -> usize {
        match self {
            Self::Token { value, .. } => value.chars().count(),
            Self::Group { tokens, .. } => tokens.iter().map(Self::char_len).sum(),
        }
    }

    /// Returns the first leaf token in a flattened walk, if any.
    pub fn first_leaf(&self) -> Option<(TokenKind, &str)> {
        match self {
            Self::Token { kind, value } => Some((*kind, value.as_str())),
            Self::Group { tokens, .. } => {
                for tok in tokens {
                    if let Some(leaf) = tok.first_leaf() {
                        return Some(leaf);
                    }
                }
                None
            }
        }
    }

    /// Check whether this node ends with `\n` or `\r` when flattened.
    pub fn ends_with_line_break(&self) -> bool {
        match self {
            Self::Token { value, .. } => value.ends_with('\n') || value.ends_with('\r'),
            Self::Group { tokens, .. } => {
                for tok in tokens.iter().rev() {
                    if !tok.is_empty_text() {
                        return tok.ends_with_line_break();
                    }
                }
                false
            }
        }
    }

    #[inline]
    pub fn is_empty_text(&self) -> bool {
        match self {
            Self::Token { value, .. } => value.is_empty(),
            Self::Group { tokens, .. } => tokens.iter().all(Self::is_empty_text),
        }
    }

    /// Replace `tokens[start..=end]` with a `Group` of `grp_kind`, optionally extending
    /// `tokens[start]` if `extend && tokens[start].group_kind() == Some(grp_kind)`.
    pub fn group_tokens(&mut self, grp_kind: GroupKind, start: usize, end: usize, extend: bool) {
        let Some(tokens) = self.children_mut() else {
            return;
        };
        if start > end || end >= tokens.len() {
            return;
        }
        if extend && tokens[start].group_kind() == Some(grp_kind) {
            let extra: Vec<Node> = tokens.drain(start + 1..=end).collect();
            if let Some(children) = tokens[start].children_mut() {
                children.extend(extra);
            }
        } else {
            let subtokens: Vec<Node> = tokens
                .splice(
                    start..=end,
                    std::iter::once(Node::Token {
                        kind: TokenKind::Text,
                        value: String::new(),
                    }),
                )
                .collect();
            tokens[start] = Node::Group {
                kind: grp_kind,
                tokens: subtokens,
            };
        }
    }
}

/// Find next non-whitespace token index strictly after `idx` (`None` -> start at 0).
#[inline]
pub fn token_next_ws(tokens: &[Node], idx: Option<usize>, skip_ws: bool) -> Option<usize> {
    let start = match idx {
        None => 0,
        Some(i) => i + 1,
    };
    for (offset, tok) in tokens.get(start..)?.iter().enumerate() {
        if !skip_ws || !tok.is_whitespace() {
            return Some(start + offset);
        }
    }
    None
}

/// Find previous non-whitespace token index strictly before `idx`.
#[inline]
pub fn token_prev_ws(tokens: &[Node], idx: usize, skip_ws: bool) -> Option<usize> {
    (0..idx)
        .rev()
        .find(|&i| !skip_ws || !tokens[i].is_whitespace())
}

/// Find next token index strictly after `after` matching predicate `pred`.
#[inline]
pub fn token_next_by<F>(tokens: &[Node], after: Option<usize>, pred: F) -> Option<usize>
where
    F: Fn(&Node) -> bool,
{
    let start = match after {
        None => 0,
        Some(i) => i + 1,
    };
    for (offset, tok) in tokens.get(start..)?.iter().enumerate() {
        if pred(tok) {
            return Some(start + offset);
        }
    }
    None
}
