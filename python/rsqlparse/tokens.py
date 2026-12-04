"""SQL token types matching `sqlparse.tokens`."""

from typing import Any, Optional, Tuple


class _TokenType(tuple):
    parent: Optional["_TokenType"] = None

    def __contains__(self, item: Any) -> bool:
        return item is not None and (self is item or item[: len(self)] == self)

    def __getattr__(self, name: str) -> "_TokenType":
        if name.startswith("__"):
            return super().__getattr__(name)
        new = _TokenType(self + (name,))
        setattr(self, name, new)
        new.parent = self
        return new

    def __repr__(self) -> str:
        return "Token" + ("." if self else "") + ".".join(self)


Token = _TokenType()

# Special token types
Text = Token.Text
Whitespace = Text.Whitespace
Newline = Whitespace.Newline
Error = Token.Error
Other = Token.Other

# Common token types for source code
Keyword = Token.Keyword
Name = Token.Name
Literal = Token.Literal
String = Literal.String
Number = Literal.Number
Punctuation = Token.Punctuation
Operator = Token.Operator
Comparison = Operator.Comparison
Wildcard = Token.Wildcard
Comment = Token.Comment
Assignment = Token.Assignment

# Generic types for non-source code
Generic = Token.Generic
Command = Generic.Command

# Aliases
Token.Token = Token
Token.String = String
Token.Number = Number

# SQL specific tokens
DML = Keyword.DML
DDL = Keyword.DDL
CTE = Keyword.CTE

# Ordered tuple mirroring `src/tokens.rs::TokenKind` discriminants (0..=34).
TOKEN_TYPES_BY_ID: Tuple[_TokenType, ...] = (
    Text,                       # 0
    Whitespace,                 # 1
    Newline,                    # 2
    Error,                      # 3
    Other,                      # 4
    Keyword,                    # 5
    Keyword.DML,                # 6
    Keyword.DDL,                # 7
    Keyword.CTE,                # 8
    Keyword.DCL,                # 9
    Keyword.Order,              # 10
    Keyword.TZCast,             # 11
    Name,                       # 12
    Name.Builtin,               # 13
    Name.Placeholder,           # 14
    Literal,                    # 15
    String,                     # 16
    String.Single,              # 17
    String.Symbol,              # 18
    Number,                     # 19
    Number.Integer,             # 20
    Number.Float,               # 21
    Number.Hexadecimal,         # 22
    Punctuation,                # 23
    Operator,                   # 24
    Operator.Comparison,        # 25
    Wildcard,                   # 26
    Comment,                    # 27
    Comment.Single,             # 28
    Comment.Single.Hint,        # 29
    Comment.Multiline,          # 30
    Comment.Multiline.Hint,     # 31
    Assignment,                 # 32
    Generic,                    # 33
    Command,                    # 34
)
