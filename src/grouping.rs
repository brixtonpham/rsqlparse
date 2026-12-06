//! Pure-Rust 25-pass SQL AST grouper with bounded depth and token limits.
//!
//! Mirrors `sqlparse.engine.grouping` while guaranteeing O(n) safety and
//! surfacing `SQLParseError` messages compatible with upstream `sqlparse`.

use crate::ast::{token_next_by, token_next_ws, token_prev_ws, GroupKind, Node};
use crate::tokens::TokenKind;

/// Default maximum grouping recursion depth (matches `sqlparse.engine.grouping.MAX_GROUPING_DEPTH`).
pub const DEFAULT_MAX_GROUPING_DEPTH: usize = 100;

/// Default maximum tokens in a single grouping call (matches `sqlparse.engine.grouping.MAX_GROUPING_TOKENS`).
pub const DEFAULT_MAX_GROUPING_TOKENS: usize = 10_000;

/// Limits enforced during grouping to prevent DoS / stack exhaustion.
#[derive(Debug, Clone, Copy)]
pub struct GroupingLimits {
    pub max_depth: Option<usize>,
    pub max_tokens: Option<usize>,
}

impl Default for GroupingLimits {
    fn default() -> Self {
        Self {
            max_depth: Some(DEFAULT_MAX_GROUPING_DEPTH),
            max_tokens: Some(DEFAULT_MAX_GROUPING_TOKENS),
        }
    }
}

/// Error returned when grouping limits are exceeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

#[inline]
fn check_limits(tlist: &Node, depth: usize, limits: GroupingLimits) -> Result<(), ParseError> {
    if let Some(max_depth) = limits.max_depth {
        if depth > max_depth {
            return Err(ParseError(format!(
                "Maximum grouping depth exceeded ({max_depth})."
            )));
        }
    }
    if let Some(max_tokens) = limits.max_tokens {
        if tlist.children().len() > max_tokens {
            return Err(ParseError(format!(
                "Maximum number of tokens exceeded ({max_tokens})."
            )));
        }
    }
    Ok(())
}

#[inline]
fn is_numerical(node: &Node) -> bool {
    matches!(
        node.token_kind(),
        Some(TokenKind::Number | TokenKind::NumberInteger | TokenKind::NumberFloat)
    )
}

#[inline]
fn is_string(node: &Node) -> bool {
    matches!(
        node.token_kind(),
        Some(TokenKind::String | TokenKind::StringSingle | TokenKind::StringSymbol)
    )
}

#[inline]
fn is_name_or_placeholder(node: &Node) -> bool {
    matches!(
        node.token_kind(),
        Some(TokenKind::Name | TokenKind::NamePlaceholder)
    )
}

#[inline]
fn is_delimiter_index(parent_kind: Option<GroupKind>, idx: usize, len: usize) -> bool {
    parent_kind.is_some_and(GroupKind::is_delimited) && (idx == 0 || idx + 1 == len)
}

#[inline]
fn matches_open(cls: GroupKind, node: &Node) -> bool {
    match cls {
        GroupKind::SquareBrackets => node.matches_single(TokenKind::Punctuation, "["),
        GroupKind::Parenthesis => node.matches_single(TokenKind::Punctuation, "("),
        GroupKind::Case => node.matches_single(TokenKind::Keyword, "CASE"),
        GroupKind::If => node.matches_single(TokenKind::Keyword, "IF"),
        GroupKind::For => node.matches_any(TokenKind::Keyword, &["FOR", "FOREACH"]),
        GroupKind::Begin => node.matches_single(TokenKind::Keyword, "BEGIN"),
        _ => false,
    }
}

#[inline]
fn matches_close(cls: GroupKind, node: &Node) -> bool {
    match cls {
        GroupKind::SquareBrackets => node.matches_single(TokenKind::Punctuation, "]"),
        GroupKind::Parenthesis => node.matches_single(TokenKind::Punctuation, ")"),
        GroupKind::Case => node.matches_single(TokenKind::Keyword, "END"),
        GroupKind::If => node.matches_single(TokenKind::Keyword, "END IF"),
        GroupKind::For => node.matches_single(TokenKind::Keyword, "END LOOP"),
        GroupKind::Begin => node.matches_single(TokenKind::Keyword, "END"),
        _ => false,
    }
}

/// Group balanced open/close pairs (`()`, `[]`, `CASE..END`, `IF..END IF`, `FOR..END LOOP`, `BEGIN..END`).
fn group_matching(
    tlist: &mut Node,
    cls: GroupKind,
    depth: usize,
    limits: GroupingLimits,
) -> Result<(), ParseError> {
    check_limits(tlist, depth, limits)?;

    let mut opens: Vec<usize> = Vec::new();
    let mut tidx = 0usize;

    loop {
        let len = tlist.children().len();
        if tidx >= len {
            break;
        }

        if tlist.children()[tidx].is_whitespace() {
            tidx += 1;
            continue;
        }

        if tlist.children()[tidx].is_group() && tlist.children()[tidx].group_kind() != Some(cls) {
            if let Some(children) = tlist.children_mut() {
                group_matching(&mut children[tidx], cls, depth + 1, limits)?;
            }
            tidx += 1;
            continue;
        }

        if matches_open(cls, &tlist.children()[tidx]) {
            opens.push(tidx);
            tidx += 1;
        } else if matches_close(cls, &tlist.children()[tidx]) {
            if let Some(open_idx) = opens.pop() {
                // Depth check when nesting same-kind delimiters (e.g. `((((...))))`).
                // Mirrors upstream depth cap behavior on deeply nested groups.
                if let Some(max_depth) = limits.max_depth {
                    if depth + opens.len() + 1 > max_depth {
                        return Err(ParseError(format!(
                            "Maximum grouping depth exceeded ({max_depth})."
                        )));
                    }
                }
                let close_idx = tidx;
                tlist.group_tokens(cls, open_idx, close_idx, false);
                tidx = open_idx + 1;
            } else {
                tidx += 1;
            }
        } else {
            tidx += 1;
        }
    }

    Ok(())
}

/// Generic infix-operator grouper mirroring `_group()` in `sqlparse/engine/grouping.py`.
#[allow(clippy::too_many_arguments)]
fn group_infix<M, VP, VN, P>(
    tlist: &mut Node,
    cls: GroupKind,
    match_fn: &M,
    valid_prev: &VP,
    valid_next: &VN,
    post: &P,
    extend: bool,
    recurse: bool,
    depth: usize,
    limits: GroupingLimits,
) -> Result<(), ParseError>
where
    M: Fn(&Node) -> bool,
    VP: Fn(&Node) -> bool,
    VN: Fn(Option<&Node>) -> bool,
    P: Fn(&mut Node, usize, usize, Option<usize>) -> (usize, usize),
{
    check_limits(tlist, depth, limits)?;

    let parent_kind = tlist.group_kind();
    let mut pidx: Option<usize> = None;
    let mut tidx = 0usize;

    loop {
        let len = tlist.children().len();
        if tidx >= len {
            break;
        }

        if tlist.children()[tidx].is_whitespace() {
            tidx += 1;
            continue;
        }

        if recurse
            && tlist.children()[tidx].is_group()
            && tlist.children()[tidx].group_kind() != Some(cls)
        {
            if let Some(children) = tlist.children_mut() {
                group_infix(
                    &mut children[tidx],
                    cls,
                    match_fn,
                    valid_prev,
                    valid_next,
                    post,
                    extend,
                    true,
                    depth + 1,
                    limits,
                )?;
            }
        }

        let is_match = match_fn(&tlist.children()[tidx]);
        if is_match {
            let nidx = token_next_ws(tlist.children(), Some(tidx), true);
            let cur_len = tlist.children().len();
            let can_group = if let Some(p) = pidx {
                let prev_ok = valid_prev(&tlist.children()[p])
                    && !is_delimiter_index(parent_kind, p, cur_len);
                let next_ok = valid_next(nidx.map(|n| &tlist.children()[n]))
                    && nidx.is_none_or(|n| !is_delimiter_index(parent_kind, n, cur_len));
                prev_ok && next_ok
            } else {
                false
            };

            if can_group {
                let p = pidx.unwrap_or(0);
                let (from_idx, to_idx) = post(tlist, p, tidx, nidx);

                // Recurse into any groups inside `tidx + 1..=to_idx` before collapsing them.
                if recurse && to_idx > tidx {
                    for scan in (tidx + 1)..=to_idx {
                        if tlist.children()[scan].is_group()
                            && tlist.children()[scan].group_kind() != Some(cls)
                        {
                            if let Some(children) = tlist.children_mut() {
                                group_infix(
                                    &mut children[scan],
                                    cls,
                                    match_fn,
                                    valid_prev,
                                    valid_next,
                                    post,
                                    extend,
                                    true,
                                    depth + 1,
                                    limits,
                                )?;
                            }
                        }
                    }
                }

                tlist.group_tokens(cls, from_idx, to_idx, extend);
                pidx = Some(from_idx);
                tidx = from_idx + 1;
                continue;
            }
        }

        pidx = Some(tidx);
        tidx += 1;
    }

    Ok(())
}

/// Depth-first bottom-up recursion helper mirroring `@recurse(skip_cls)` in `sqlparse/utils.py`.
fn recurse_sublists<F>(
    tlist: &mut Node,
    skip: Option<GroupKind>,
    depth: usize,
    limits: GroupingLimits,
    f: &F,
) -> Result<(), ParseError>
where
    F: Fn(&mut Node),
{
    if let Some(max_depth) = limits.max_depth {
        if depth > max_depth + 4 {
            return Err(ParseError(format!(
                "Maximum grouping depth exceeded ({max_depth})."
            )));
        }
    }
    if let Some(children) = tlist.children_mut() {
        for child in children.iter_mut() {
            if child.is_group() && child.group_kind() != skip {
                recurse_sublists(child, skip, depth + 1, limits, f)?;
            }
        }
    }
    f(tlist);
    Ok(())
}

// ---------------------------------------------------------------------------
// Individual grouping passes (in exact upstream order)
// ---------------------------------------------------------------------------

fn group_comments_local(tlist: &mut Node) {
    let mut tidx = token_next_by(tlist.children(), None, |t| {
        t.token_kind().is_some_and(TokenKind::is_comment)
    });
    while let Some(start) = tidx {
        // Find first token at or after `start` that is neither Comment nor Newline.
        let end_non_match = tlist.children()[start..]
            .iter()
            .position(|tk| !(tk.token_kind().is_some_and(TokenKind::is_comment) || tk.is_newline()))
            .map(|rel| start + rel);

        let Some(eidx) = end_non_match else {
            // Tail is all comments/newlines (CVE-2026-71491 O(n^2) guard).
            break;
        };
        if let Some(prev_eidx) = token_prev_ws(tlist.children(), eidx, false) {
            tlist.group_tokens(GroupKind::Comment, start, prev_eidx, false);
        }
        tidx = token_next_by(tlist.children(), Some(start), |t| {
            t.token_kind().is_some_and(TokenKind::is_comment)
        });
    }
}

fn group_over_local(tlist: &mut Node) {
    let mut tidx = token_next_by(tlist.children(), None, |t| {
        t.matches_single(TokenKind::Keyword, "OVER")
    });
    while let Some(start) = tidx {
        if let Some(nidx) = token_next_ws(tlist.children(), Some(start), true) {
            let next = &tlist.children()[nidx];
            if next.group_kind() == Some(GroupKind::Parenthesis)
                || next.token_kind().is_some_and(TokenKind::is_name)
            {
                tlist.group_tokens(GroupKind::Over, start, nidx, false);
            }
        }
        tidx = token_next_by(tlist.children(), Some(start), |t| {
            t.matches_single(TokenKind::Keyword, "OVER")
        });
    }
}

fn group_functions_local(tlist: &mut Node) {
    let mut has_create = false;
    let mut has_table = false;
    let mut has_as = false;
    for tok in tlist.children() {
        if let Some(val) = tok.as_token_value() {
            if val.eq_ignore_ascii_case("CREATE") {
                has_create = true;
            } else if val.eq_ignore_ascii_case("TABLE") {
                has_table = true;
            } else if val.eq_ignore_ascii_case("AS") {
                has_as = true;
            }
        }
    }
    if has_create && has_table && !has_as {
        return;
    }

    let mut tidx = token_next_by(tlist.children(), None, |t| {
        t.token_kind().is_some_and(TokenKind::is_name)
    });
    while let Some(start) = tidx {
        if let Some(nidx) = token_next_ws(tlist.children(), Some(start), true) {
            if tlist.children()[nidx].group_kind() == Some(GroupKind::Parenthesis) {
                let eidx = match token_next_ws(tlist.children(), Some(nidx), true) {
                    Some(over_idx)
                        if tlist.children()[over_idx].group_kind() == Some(GroupKind::Over) =>
                    {
                        over_idx
                    }
                    _ => nidx,
                };
                tlist.group_tokens(GroupKind::Function, start, eidx, false);
            }
        }
        tidx = token_next_by(tlist.children(), Some(start), |t| {
            t.token_kind().is_some_and(TokenKind::is_name)
        });
    }
}

const WHERE_CLOSE: &[&str] = &[
    "ORDER BY",
    "GROUP BY",
    "LIMIT",
    "UNION",
    "UNION ALL",
    "EXCEPT",
    "INTERSECT",
    "HAVING",
    "RETURNING",
    "INTO",
];

fn group_where_local(tlist: &mut Node) {
    let is_bracket = tlist.group_kind().is_some_and(GroupKind::is_bracket_group);

    let mut tidx = token_next_by(tlist.children(), None, |t| {
        t.matches_single(TokenKind::Keyword, "WHERE")
    });
    while let Some(start) = tidx {
        let close = token_next_by(tlist.children(), Some(start), |t| {
            t.matches_any(TokenKind::Keyword, WHERE_CLOSE)
        });

        let len = tlist.children().len();
        let eidx = match close {
            Some(c) if c > 0 => c - 1,
            Some(_) => start,
            None => {
                if is_bracket && len >= 2 {
                    len - 2
                } else {
                    len - 1
                }
            }
        };
        if eidx >= start {
            tlist.group_tokens(GroupKind::Where, start, eidx, false);
        }
        tidx = token_next_by(tlist.children(), Some(start), |t| {
            t.matches_single(TokenKind::Keyword, "WHERE")
        });
    }
}

fn group_period(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    group_infix(
        tlist,
        GroupKind::Identifier,
        &|tok| {
            tok.matches_single(TokenKind::Punctuation, ".")
                || tok.matches_single(TokenKind::Operator, "->")
                || tok.matches_single(TokenKind::Operator, "->>")
        },
        &|prev| {
            matches!(
                prev.group_kind(),
                Some(GroupKind::SquareBrackets | GroupKind::Identifier)
            ) || matches!(
                prev.token_kind(),
                Some(TokenKind::Name | TokenKind::StringSymbol)
            )
        },
        &|_| true,
        &|tl, pidx, tidx, nidx| {
            let valid_next = nidx.is_some_and(|n| {
                let tok = &tl.children()[n];
                matches!(
                    tok.group_kind(),
                    Some(GroupKind::SquareBrackets | GroupKind::Function)
                ) || matches!(
                    tok.token_kind(),
                    Some(
                        TokenKind::Name
                            | TokenKind::StringSymbol
                            | TokenKind::Wildcard
                            | TokenKind::StringSingle
                    )
                )
            });
            if valid_next {
                (pidx, nidx.unwrap_or(tidx))
            } else {
                (pidx, tidx)
            }
        },
        true,
        true,
        0,
        limits,
    )
}

fn group_arrays(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    group_infix(
        tlist,
        GroupKind::Identifier,
        &|tok| tok.group_kind() == Some(GroupKind::SquareBrackets),
        &|prev| {
            matches!(
                prev.group_kind(),
                Some(GroupKind::SquareBrackets | GroupKind::Identifier | GroupKind::Function)
            ) || matches!(
                prev.token_kind(),
                Some(TokenKind::Name | TokenKind::StringSymbol)
            )
        },
        &|_| true,
        &|_, pidx, tidx, _| (pidx, tidx),
        true,
        false,
        0,
        limits,
    )
}

fn group_identifier_local(tlist: &mut Node) {
    let mut tidx = token_next_by(tlist.children(), None, |t| {
        matches!(
            t.token_kind(),
            Some(TokenKind::StringSymbol | TokenKind::Name)
        )
    });
    while let Some(idx) = tidx {
        tlist.group_tokens(GroupKind::Identifier, idx, idx, false);
        tidx = token_next_by(tlist.children(), Some(idx), |t| {
            matches!(
                t.token_kind(),
                Some(TokenKind::StringSymbol | TokenKind::Name)
            )
        });
    }
}

fn group_order_local(tlist: &mut Node) {
    let mut tidx = token_next_by(tlist.children(), None, |t| {
        t.token_kind() == Some(TokenKind::KeywordOrder)
    });
    while let Some(mut idx) = tidx {
        if let Some(pidx) = token_prev_ws(tlist.children(), idx, true) {
            let prev = &tlist.children()[pidx];
            if prev.group_kind() == Some(GroupKind::Identifier)
                || prev.token_kind().is_some_and(TokenKind::is_number)
            {
                tlist.group_tokens(GroupKind::Identifier, pidx, idx, false);
                idx = pidx;
            }
        }
        tidx = token_next_by(tlist.children(), Some(idx), |t| {
            t.token_kind() == Some(TokenKind::KeywordOrder)
        });
    }
}

fn group_typecasts(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    group_infix(
        tlist,
        GroupKind::Identifier,
        &|tok| tok.matches_single(TokenKind::Punctuation, "::"),
        &|_| true,
        &|next| next.is_some(),
        &|_, pidx, tidx, nidx| (pidx, nidx.unwrap_or(tidx)),
        true,
        true,
        0,
        limits,
    )
}

fn group_tzcasts(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    group_infix(
        tlist,
        GroupKind::Identifier,
        &|tok| tok.token_kind() == Some(TokenKind::KeywordTzCast),
        &|_| true,
        &|next| {
            next.is_some_and(|n| {
                n.is_whitespace()
                    || n.matches_single(TokenKind::Keyword, "AS")
                    || n.matches_kind_only(TokenKind::StringSingle)
            })
        },
        &|_, pidx, tidx, nidx| (pidx, nidx.unwrap_or(tidx)),
        true,
        true,
        0,
        limits,
    )
}

const TYPED_LITERAL_EXTEND: &[&str] = &["DAY", "HOUR", "MINUTE", "MONTH", "SECOND", "YEAR"];

fn group_typed_literal(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    group_infix(
        tlist,
        GroupKind::TypedLiteral,
        &|tok| {
            tok.matches_kind_only(TokenKind::NameBuiltin)
                || tok.matches_single(TokenKind::Keyword, "TIMESTAMP")
        },
        &|_| true,
        &|next| next.is_some_and(|n| n.matches_kind_only(TokenKind::StringSingle)),
        &|_, _, tidx, nidx| (tidx, nidx.unwrap_or(tidx)),
        false,
        true,
        0,
        limits,
    )?;
    group_infix(
        tlist,
        GroupKind::TypedLiteral,
        &|tok| tok.group_kind() == Some(GroupKind::TypedLiteral),
        &|_| true,
        &|next| next.is_some_and(|n| n.matches_any(TokenKind::Keyword, TYPED_LITERAL_EXTEND)),
        &|_, _, tidx, nidx| (tidx, nidx.unwrap_or(tidx)),
        true,
        true,
        0,
        limits,
    )
}

fn group_operator(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    let is_valid = |tok: &Node| -> bool {
        matches!(
            tok.group_kind(),
            Some(
                GroupKind::SquareBrackets
                    | GroupKind::Parenthesis
                    | GroupKind::Function
                    | GroupKind::Identifier
                    | GroupKind::Operation
                    | GroupKind::TypedLiteral
            )
        ) || is_numerical(tok)
            || is_string(tok)
            || is_name_or_placeholder(tok)
            || tok.matches_any(
                TokenKind::Keyword,
                &["CURRENT_DATE", "CURRENT_TIME", "CURRENT_TIMESTAMP"],
            )
    };

    group_infix(
        tlist,
        GroupKind::Operation,
        &|tok| {
            matches!(
                tok.token_kind(),
                Some(TokenKind::Operator | TokenKind::Wildcard)
            )
        },
        &is_valid,
        &|next| next.is_some_and(is_valid),
        &|tl, pidx, tidx, nidx| {
            if let Some(children) = tl.children_mut() {
                if let Node::Token { kind, .. } = &mut children[tidx] {
                    *kind = TokenKind::Operator;
                }
            }
            (pidx, nidx.unwrap_or(tidx))
        },
        false,
        true,
        0,
        limits,
    )
}

fn group_comparison(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    let is_valid = |tok: &Node| -> bool {
        matches!(
            tok.group_kind(),
            Some(
                GroupKind::Parenthesis
                    | GroupKind::Function
                    | GroupKind::Identifier
                    | GroupKind::Operation
                    | GroupKind::TypedLiteral
            )
        ) || is_numerical(tok)
            || is_string(tok)
            || is_name_or_placeholder(tok)
            || (tok.is_keyword() && tok.normalized_eq("NULL"))
    };

    group_infix(
        tlist,
        GroupKind::Comparison,
        &|tok| tok.token_kind() == Some(TokenKind::OperatorComparison),
        &is_valid,
        &|next| next.is_some_and(is_valid),
        &|_, pidx, tidx, nidx| (pidx, nidx.unwrap_or(tidx)),
        false,
        true,
        0,
        limits,
    )
}

fn group_as(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    group_infix(
        tlist,
        GroupKind::Identifier,
        &|tok| tok.is_keyword() && tok.normalized_eq("AS"),
        &|prev| prev.normalized_eq("NULL") || !prev.is_keyword(),
        &|next| {
            next.is_some_and(|n| {
                !matches!(
                    n.token_kind(),
                    Some(TokenKind::KeywordDml | TokenKind::KeywordDdl | TokenKind::KeywordCte)
                )
            })
        },
        &|_, pidx, tidx, nidx| (pidx, nidx.unwrap_or(tidx)),
        true,
        true,
        0,
        limits,
    )
}

fn group_aliased_local(tlist: &mut Node) {
    let is_alias_lhs = |tok: &Node| -> bool {
        matches!(
            tok.group_kind(),
            Some(
                GroupKind::Parenthesis
                    | GroupKind::Function
                    | GroupKind::Case
                    | GroupKind::Identifier
                    | GroupKind::Operation
                    | GroupKind::Comparison
            )
        ) || tok.token_kind().is_some_and(TokenKind::is_number)
    };

    let mut tidx = token_next_by(tlist.children(), None, is_alias_lhs);
    while let Some(idx) = tidx {
        if let Some(nidx) = token_next_ws(tlist.children(), Some(idx), true) {
            if tlist.children()[nidx].group_kind() == Some(GroupKind::Identifier) {
                tlist.group_tokens(GroupKind::Identifier, idx, nidx, true);
            }
        }
        tidx = token_next_by(tlist.children(), Some(idx), is_alias_lhs);
    }
}

fn group_assignment(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    group_infix(
        tlist,
        GroupKind::Assignment,
        &|tok| tok.matches_single(TokenKind::Assignment, ":="),
        &|prev| prev.token_kind() != Some(TokenKind::Keyword),
        &|next| next.is_some_and(|n| n.token_kind() != Some(TokenKind::Keyword)),
        &|tl, pidx, tidx, nidx| {
            let mut end = nidx.unwrap_or(tidx);
            if let Some(snidx) = token_next_by(tl.children(), Some(end), |t| {
                t.matches_single(TokenKind::Punctuation, ";")
            }) {
                end = snidx;
            }
            (pidx, end)
        },
        true,
        true,
        0,
        limits,
    )
}

fn align_comments_local(tlist: &mut Node) {
    let mut tidx = token_next_by(tlist.children(), None, |t| {
        t.group_kind() == Some(GroupKind::Comment)
    });
    while let Some(mut idx) = tidx {
        if let Some(pidx) = token_prev_ws(tlist.children(), idx, true) {
            if tlist.children()[pidx].is_group() {
                // In Python: `tlist.group_tokens(sql.TokenList, pidx, tidx, extend=True)`.
                // Since every Group subclass is `isinstance(..., TokenList)`, `extend=True`
                // ALWAYS extends `prev_` in place, keeping its original `GroupKind`!
                let extra: Vec<Node> = tlist
                    .children_mut()
                    .map(|c| c.drain(pidx + 1..=idx).collect())
                    .unwrap_or_default();
                if let Some(children) = tlist.children_mut() {
                    if let Some(prev_children) = children[pidx].children_mut() {
                        prev_children.extend(extra);
                    }
                }
                idx = pidx;
            }
        }
        tidx = token_next_by(tlist.children(), Some(idx), |t| {
            t.group_kind() == Some(GroupKind::Comment)
        });
    }
}

fn group_identifier_list(tlist: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    let is_valid = |tok: &Node| -> bool {
        matches!(
            tok.group_kind(),
            Some(
                GroupKind::Function
                    | GroupKind::Case
                    | GroupKind::Identifier
                    | GroupKind::Comparison
                    | GroupKind::IdentifierList
                    | GroupKind::Operation
            )
        ) || tok.matches_any(TokenKind::Keyword, &["null", "role"])
            || is_numerical(tok)
            || is_string(tok)
            || is_name_or_placeholder(tok)
            || tok.token_kind().is_some_and(|k| {
                matches!(
                    k,
                    TokenKind::Keyword | TokenKind::Comment | TokenKind::Wildcard
                )
            })
    };

    group_infix(
        tlist,
        GroupKind::IdentifierList,
        &|tok| tok.matches_single(TokenKind::Punctuation, ","),
        &is_valid,
        &|next| next.is_some_and(is_valid),
        &|_, pidx, tidx, nidx| (pidx, nidx.unwrap_or(tidx)),
        true,
        true,
        0,
        limits,
    )
}

fn group_values_local(tlist: &mut Node) {
    let mut tidx = token_next_by(tlist.children(), None, |t| {
        t.matches_single(TokenKind::Keyword, "VALUES")
    });
    let Some(start_idx) = tidx else {
        return;
    };
    let mut end_idx: Option<usize> = None;
    while let Some(idx) = tidx {
        if tlist.children()[idx].group_kind() == Some(GroupKind::Parenthesis) {
            end_idx = Some(idx);
        }
        tidx = token_next_ws(tlist.children(), Some(idx), true);
    }
    if let Some(end) = end_idx {
        tlist.group_tokens(GroupKind::Values, start_idx, end, true);
    }
}

/// Run the full 25-pass SQL grouper on a `Statement` node.
pub fn group(stmt: &mut Node, limits: GroupingLimits) -> Result<(), ParseError> {
    recurse_sublists(
        stmt,
        Some(GroupKind::Comment),
        0,
        limits,
        &group_comments_local,
    )?;

    group_matching(stmt, GroupKind::SquareBrackets, 0, limits)?;
    group_matching(stmt, GroupKind::Parenthesis, 0, limits)?;
    group_matching(stmt, GroupKind::Case, 0, limits)?;
    group_matching(stmt, GroupKind::If, 0, limits)?;
    group_matching(stmt, GroupKind::For, 0, limits)?;
    group_matching(stmt, GroupKind::Begin, 0, limits)?;

    recurse_sublists(stmt, Some(GroupKind::Over), 0, limits, &group_over_local)?;
    recurse_sublists(
        stmt,
        Some(GroupKind::Function),
        0,
        limits,
        &group_functions_local,
    )?;
    recurse_sublists(stmt, Some(GroupKind::Where), 0, limits, &group_where_local)?;

    group_period(stmt, limits)?;
    group_arrays(stmt, limits)?;

    recurse_sublists(
        stmt,
        Some(GroupKind::Identifier),
        0,
        limits,
        &group_identifier_local,
    )?;
    recurse_sublists(
        stmt,
        Some(GroupKind::Identifier),
        0,
        limits,
        &group_order_local,
    )?;

    group_typecasts(stmt, limits)?;
    group_tzcasts(stmt, limits)?;
    group_typed_literal(stmt, limits)?;
    group_operator(stmt, limits)?;
    group_comparison(stmt, limits)?;
    group_as(stmt, limits)?;

    recurse_sublists(stmt, None, 0, limits, &group_aliased_local)?;

    group_assignment(stmt, limits)?;

    recurse_sublists(stmt, None, 0, limits, &align_comments_local)?;

    group_identifier_list(stmt, limits)?;
    group_values_local(stmt);

    Ok(())
}
