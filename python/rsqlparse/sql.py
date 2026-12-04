"""Syntactical elements of SQL matching `sqlparse.sql`."""

import re
from typing import Any, Tuple

from rsqlparse import tokens as T
from rsqlparse.utils import imt, remove_quotes


class NameAliasMixin:
    """Implements get_real_name and get_alias."""

    def get_real_name(self):
        """Returns the real name (object name) of this identifier."""
        dot_idx = None
        for idx, tok in enumerate(self.tokens):
            if tok.match(T.Punctuation, "."):
                dot_idx = idx
        return self._get_first_name(dot_idx, real_name=True)

    def get_alias(self):
        """Returns the alias for this identifier or ``None``."""
        kw_idx, kw = self.token_next_by(m=(T.Keyword, "AS"))
        if kw is not None:
            return self._get_first_name(kw_idx + 1, keywords=True)

        _, ws = self.token_next_by(t=T.Whitespace)
        if len(self.tokens) > 2 and ws is not None:
            return self._get_first_name(reverse=True)
        return None


class Token:
    """Base class for all other classes in this module."""

    __slots__ = (
        "is_group",
        "is_keyword",
        "is_newline",
        "is_whitespace",
        "normalized",
        "parent",
        "ttype",
        "value",
    )

    def __init__(self, ttype, value):
        value = str(value)
        self.value = value
        self.ttype = ttype
        self.parent = None
        self.is_group = False
        self.is_keyword = ttype in T.Keyword
        self.is_whitespace = self.ttype in T.Whitespace
        self.is_newline = self.ttype in T.Newline
        self.normalized = value.upper() if self.is_keyword else value

    def __str__(self):
        return self.value

    def __repr__(self):
        cls = self._get_repr_name()
        value = self._get_repr_value()
        q = '"' if value.startswith("'") and value.endswith("'") else "'"
        return "<{cls} {q}{value}{q} at 0x{id:2X}>".format(id=id(self), **locals())

    def _get_repr_name(self):
        return str(self.ttype).split(".")[-1]

    def _get_repr_value(self):
        raw = str(self)
        if len(raw) > 7:
            raw = raw[:6] + "..."
        return re.sub(r"\s+", " ", raw)

    def flatten(self):
        """Resolve subgroups."""
        yield self

    def match(self, ttype, values, regex=False):
        """Checks whether the token matches the given arguments."""
        type_matched = self.ttype is ttype
        if not type_matched or values is None:
            return type_matched

        if isinstance(values, str):
            values = (values,)

        if regex:
            flag = re.IGNORECASE if self.is_keyword else 0
            values = (re.compile(v, flag) for v in values)
            return any(pattern.search(self.normalized) for pattern in values)

        if self.is_keyword:
            values = (v.upper() for v in values)

        return self.normalized in values

    def within(self, group_cls):
        """Returns ``True`` if this token is within *group_cls*."""
        parent = self.parent
        while parent:
            if isinstance(parent, group_cls):
                return True
            parent = parent.parent
        return False

    def is_child_of(self, other):
        """Returns ``True`` if this token is a direct child of *other*."""
        return self.parent == other

    def has_ancestor(self, other):
        """Returns ``True`` if *other* is in this token's ancestry."""
        parent = self.parent
        while parent:
            if parent == other:
                return True
            parent = parent.parent
        return False


_TOKEN_NEW = object.__new__


def _make_token_fast(ttype, value, is_kw, is_ws, is_nl):
    """Fast constructor used by the Rust AST materializer."""
    tok = _TOKEN_NEW(Token)
    tok.value = value
    tok.ttype = ttype
    tok.parent = None
    tok.is_group = False
    tok.is_keyword = is_kw
    tok.is_whitespace = is_ws
    tok.is_newline = is_nl
    tok.normalized = value.upper() if is_kw else value
    return tok


class TokenList(Token):
    """A group of tokens."""

    __slots__ = "tokens"

    def __init__(self, tokens=None):
        self.tokens = tokens or []
        for token in self.tokens:
            token.parent = self
        val = "".join(token.value for token in self.tokens)
        self.value = val
        self.ttype = None
        self.parent = None
        self.is_group = True
        self.is_keyword = False
        self.is_whitespace = False
        self.is_newline = False
        self.normalized = val

    def __str__(self):
        return "".join(token.value for token in self.flatten())

    def __iter__(self):
        return iter(self.tokens)

    def __getitem__(self, item):
        return self.tokens[item]

    def _get_repr_name(self):
        return type(self).__name__

    def _pprint_tree(self, max_depth=None, depth=0, f=None, _pre=""):
        """Pretty-print the object tree."""
        token_count = len(self.tokens)
        for idx, token in enumerate(self.tokens):
            cls = token._get_repr_name()
            value = token._get_repr_value()
            last = idx == (token_count - 1)
            pre = "`- " if last else "|- "
            q = '"' if value.startswith("'") and value.endswith("'") else "'"
            print(f"{_pre}{pre}{idx} {cls} {q}{value}{q}", file=f)
            if token.is_group and (max_depth is None or depth < max_depth):
                parent_pre = "   " if last else "|  "
                token._pprint_tree(max_depth, depth + 1, f, _pre + parent_pre)

    def get_token_at_offset(self, offset):
        """Returns the token that is on position offset."""
        idx = 0
        for token in self.flatten():
            end = idx + len(token.value)
            if idx <= offset < end:
                return token
            idx = end
        return None

    def flatten(self):
        """Generator yielding ungrouped tokens."""
        for token in self.tokens:
            if token.is_group:
                yield from token.flatten()
            else:
                yield token

    def get_sublists(self):
        for token in self.tokens:
            if token.is_group:
                yield token

    @property
    def _groupable_tokens(self):
        return self.tokens

    def _token_matching(self, funcs, start=0, end=None, reverse=False):
        if start is None:
            return None

        if not isinstance(funcs, (list, tuple)):
            funcs = (funcs,)

        if reverse:
            assert end is None
            indexes = range(start - 2, -1, -1)
        else:
            if end is None:
                end = len(self.tokens)
            indexes = range(start, end)
        for idx in indexes:
            token = self.tokens[idx]
            for func in funcs:
                if func(token):
                    return idx, token
        return None, None

    def token_first(self, skip_ws=True, skip_cm=False):
        def matcher(tk):
            return not (
                (skip_ws and tk.is_whitespace)
                or (skip_cm and imt(tk, t=T.Comment, i=Comment))
            )

        return self._token_matching(matcher)[1]

    def token_next_by(self, i=None, m=None, t=None, idx=-1, end=None):
        idx += 1
        return self._token_matching(lambda tk: imt(tk, i, m, t), idx, end)

    def token_not_matching(self, funcs, idx):
        funcs = (funcs,) if not isinstance(funcs, (list, tuple)) else funcs
        funcs = [lambda tk, func=func: not func(tk) for func in funcs]
        return self._token_matching(funcs, idx)

    def token_matching(self, funcs, idx):
        return self._token_matching(funcs, idx)[1]

    def token_prev(self, idx, skip_ws=True, skip_cm=False):
        return self.token_next(idx, skip_ws, skip_cm, _reverse=True)

    def token_next(self, idx, skip_ws=True, skip_cm=False, _reverse=False):
        if idx is None:
            return None, None
        idx += 1

        def matcher(tk):
            return not (
                (skip_ws and tk.is_whitespace)
                or (skip_cm and imt(tk, t=T.Comment, i=Comment))
            )

        return self._token_matching(matcher, idx, reverse=_reverse)

    def token_index(self, token, start=0):
        start = start if isinstance(start, int) else self.token_index(start)
        return start + self.tokens[start:].index(token)

    def group_tokens(self, grp_cls, start, end, include_end=True, extend=False):
        start_idx = start
        start = self.tokens[start_idx]
        end_idx = end + include_end

        if extend and isinstance(start, grp_cls):
            subtokens = self.tokens[start_idx + 1 : end_idx]
            grp = start
            grp.tokens.extend(subtokens)
            del self.tokens[start_idx + 1 : end_idx]
            grp.value += "".join(token.value for token in subtokens)
        else:
            subtokens = self.tokens[start_idx:end_idx]
            grp = grp_cls(subtokens)
            self.tokens[start_idx:end_idx] = [grp]
            grp.parent = self

        for token in subtokens:
            token.parent = grp

        return grp

    def insert_before(self, where, token):
        if not isinstance(where, int):
            where = self.token_index(where)
        token.parent = self
        self.tokens.insert(where, token)

    def insert_after(self, where, token, skip_ws=True):
        if not isinstance(where, int):
            where = self.token_index(where)
        nidx, next_ = self.token_next(where, skip_ws=skip_ws)
        token.parent = self
        if next_ is None:
            self.tokens.append(token)
        else:
            self.tokens.insert(nidx, token)

    def has_alias(self):
        return self.get_alias() is not None

    def get_alias(self):
        return None

    def get_name(self):
        return self.get_alias() or self.get_real_name()

    def get_real_name(self):
        return None

    def get_parent_name(self):
        dot_idx, _ = self.token_next_by(m=(T.Punctuation, "."))
        _, prev_ = self.token_prev(dot_idx)
        return remove_quotes(prev_.value) if prev_ is not None else None

    def _get_first_name(self, idx=None, reverse=False, keywords=False, real_name=False):
        tokens = self.tokens[idx:] if idx else self.tokens
        tokens = reversed(tokens) if reverse else tokens
        types = [T.Name, T.Wildcard, T.String.Symbol]
        if keywords:
            types.append(T.Keyword)

        for token in tokens:
            if token.ttype in types:
                return remove_quotes(token.value)
            elif isinstance(token, (Identifier, Function)):
                return token.get_real_name() if real_name else token.get_name()
        return None


class Statement(TokenList):
    """Represents a SQL statement."""

    def get_type(self):
        token = self.token_first(skip_cm=True)
        if token is None:
            return "UNKNOWN"
        elif token.ttype in (T.Keyword.DML, T.Keyword.DDL):
            return token.normalized
        elif token.ttype == T.Keyword.CTE:
            tidx = self.token_index(token)
            while tidx is not None:
                tidx, token = self.token_next(tidx, skip_ws=True)
                if isinstance(token, (Identifier, IdentifierList)):
                    tidx, token = self.token_next(tidx, skip_ws=True)
                    if token is not None and token.ttype == T.Keyword.DML:
                        return token.normalized
        return "UNKNOWN"


class Identifier(NameAliasMixin, TokenList):
    """Represents an identifier."""

    def is_wildcard(self):
        _, token = self.token_next_by(t=T.Wildcard)
        return token is not None

    def get_typecast(self):
        midx, _ = self.token_next_by(m=(T.Punctuation, "::"))
        _, next_ = self.token_next(midx, skip_ws=False)
        return next_.value if next_ else None

    def get_ordering(self):
        _, ordering = self.token_next_by(t=T.Keyword.Order)
        return ordering.normalized if ordering else None

    def get_array_indices(self):
        for token in self.tokens:
            if isinstance(token, SquareBrackets):
                yield token.tokens[1:-1]


class IdentifierList(TokenList):
    """A list of Identifiers."""

    def get_identifiers(self):
        for token in self.tokens:
            if not (token.is_whitespace or token.match(T.Punctuation, ",")):
                yield token


class TypedLiteral(TokenList):
    """A typed literal, such as ``date '2001-09-28'``."""

    M_OPEN = [(T.Name.Builtin, None), (T.Keyword, "TIMESTAMP")]
    M_CLOSE = T.String.Single, None
    M_EXTEND = T.Keyword, ("DAY", "HOUR", "MINUTE", "MONTH", "SECOND", "YEAR")


class Parenthesis(TokenList):
    """Tokens between parenthesis."""

    M_OPEN = T.Punctuation, "("
    M_CLOSE = T.Punctuation, ")"

    @property
    def _groupable_tokens(self):
        return self.tokens[1:-1]


class SquareBrackets(TokenList):
    """Tokens between square brackets."""

    M_OPEN = T.Punctuation, "["
    M_CLOSE = T.Punctuation, "]"

    @property
    def _groupable_tokens(self):
        return self.tokens[1:-1]


class Assignment(TokenList):
    """An assignment like ``var := val;``."""


class If(TokenList):
    """An 'if' clause with possible 'else if' or 'else' parts."""

    M_OPEN = T.Keyword, "IF"
    M_CLOSE = T.Keyword, "END IF"


class For(TokenList):
    """A 'FOR' loop."""

    M_OPEN = T.Keyword, ("FOR", "FOREACH")
    M_CLOSE = T.Keyword, "END LOOP"


class Comparison(TokenList):
    """A comparison used for example in WHERE clauses."""

    @property
    def left(self):
        return self.tokens[0]

    @property
    def right(self):
        return self.tokens[-1]


class Comment(TokenList):
    """A comment."""

    def is_multiline(self):
        return self.tokens and self.tokens[0].ttype == T.Comment.Multiline


class Where(TokenList):
    """A WHERE clause."""

    M_OPEN = T.Keyword, "WHERE"
    M_CLOSE = T.Keyword, (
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
    )


class Over(TokenList):
    """An OVER clause."""

    M_OPEN = T.Keyword, "OVER"


class Having(TokenList):
    """A HAVING clause."""

    M_OPEN = T.Keyword, "HAVING"
    M_CLOSE = T.Keyword, ("ORDER BY", "LIMIT")


class Case(TokenList):
    """A CASE statement with one or more WHEN and possibly an ELSE part."""

    M_OPEN = T.Keyword, "CASE"
    M_CLOSE = T.Keyword, "END"

    def get_cases(self, skip_ws=False):
        CONDITION = 1
        VALUE = 2
        ret = []
        mode = CONDITION

        for token in self.tokens:
            if token.match(T.Keyword, "CASE") or (
                skip_ws and token.ttype in T.Whitespace
            ):
                continue
            elif token.match(T.Keyword, "WHEN"):
                ret.append(([], []))
                mode = CONDITION
            elif token.match(T.Keyword, "THEN"):
                mode = VALUE
            elif token.match(T.Keyword, "ELSE"):
                ret.append((None, []))
                mode = VALUE
            elif token.match(T.Keyword, "END"):
                mode = None

            if mode and not ret:
                ret.append(([], []))

            if mode == CONDITION:
                ret[-1][0].append(token)
            elif mode == VALUE:
                ret[-1][1].append(token)

        return ret


class Function(NameAliasMixin, TokenList):
    """A function or procedure call."""

    def get_parameters(self):
        parenthesis = self.token_next_by(i=Parenthesis)[1]
        result = []
        for token in parenthesis.tokens:
            if isinstance(token, IdentifierList):
                return token.get_identifiers()
            elif imt(token, i=(Function, Identifier, TypedLiteral), t=T.Literal):
                result.append(token)
        return result

    def get_window(self):
        over_clause = self.token_next_by(i=Over)
        if not over_clause:
            return None
        return over_clause[1].tokens[-1]


class Begin(TokenList):
    """A BEGIN/END block."""

    M_OPEN = T.Keyword, "BEGIN"
    M_CLOSE = T.Keyword, "END"


class Operation(TokenList):
    """Grouping of operations."""


class Values(TokenList):
    """Grouping of values."""


class Command(TokenList):
    """Grouping of CLI commands."""


# Ordered tuple mirroring `src/ast.rs::GroupKind` discriminants (0..=20).
GROUP_CLASSES_BY_ID: Tuple[Any, ...] = (
    TokenList,       # 0
    Statement,       # 1
    Identifier,      # 2
    IdentifierList,  # 3
    TypedLiteral,    # 4
    Parenthesis,     # 5
    SquareBrackets,  # 6
    Assignment,      # 7
    If,              # 8
    For,             # 9
    Comparison,      # 10
    Comment,         # 11
    Where,           # 12
    Over,            # 13
    Having,          # 14
    Case,            # 15
    Function,        # 16
    Begin,           # 17
    Operation,       # 18
    Values,          # 19
    Command,         # 20
)
