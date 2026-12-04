//! Token types matching `sqlparse.tokens` hierarchy.

/// Compact representation of a `sqlparse.tokens._TokenType` leaf or branch.
///
/// Discriminants are stable and mirrored in `python/rsqlparse/tokens.py` for
/// O(1) array indexing when materializing Python token tuples and AST nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum TokenKind {
    Text = 0,
    Whitespace = 1,
    Newline = 2,
    Error = 3,
    Other = 4,
    Keyword = 5,
    KeywordDml = 6,
    KeywordDdl = 7,
    KeywordCte = 8,
    KeywordDcl = 9,
    KeywordOrder = 10,
    KeywordTzCast = 11,
    Name = 12,
    NameBuiltin = 13,
    NamePlaceholder = 14,
    Literal = 15,
    String = 16,
    StringSingle = 17,
    StringSymbol = 18,
    Number = 19,
    NumberInteger = 20,
    NumberFloat = 21,
    NumberHexadecimal = 22,
    Punctuation = 23,
    Operator = 24,
    OperatorComparison = 25,
    Wildcard = 26,
    Comment = 27,
    CommentSingle = 28,
    CommentSingleHint = 29,
    CommentMultiline = 30,
    CommentMultilineHint = 31,
    Assignment = 32,
    Generic = 33,
    Command = 34,
}

impl TokenKind {
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn is_keyword(self) -> bool {
        matches!(
            self,
            Self::Keyword
                | Self::KeywordDml
                | Self::KeywordDdl
                | Self::KeywordCte
                | Self::KeywordDcl
                | Self::KeywordOrder
                | Self::KeywordTzCast
        )
    }

    #[inline]
    pub const fn is_whitespace(self) -> bool {
        matches!(self, Self::Whitespace | Self::Newline)
    }

    #[inline]
    pub const fn is_newline(self) -> bool {
        matches!(self, Self::Newline)
    }

    #[inline]
    pub const fn is_comment(self) -> bool {
        matches!(
            self,
            Self::Comment
                | Self::CommentSingle
                | Self::CommentSingleHint
                | Self::CommentMultiline
                | Self::CommentMultilineHint
        )
    }

    #[inline]
    pub const fn is_comment_hint(self) -> bool {
        matches!(self, Self::CommentSingleHint | Self::CommentMultilineHint)
    }

    #[inline]
    pub const fn is_name(self) -> bool {
        matches!(self, Self::Name | Self::NameBuiltin | Self::NamePlaceholder)
    }

    #[inline]
    pub const fn is_literal(self) -> bool {
        matches!(
            self,
            Self::Literal
                | Self::String
                | Self::StringSingle
                | Self::StringSymbol
                | Self::Number
                | Self::NumberInteger
                | Self::NumberFloat
                | Self::NumberHexadecimal
        )
    }

    #[inline]
    pub const fn is_string(self) -> bool {
        matches!(self, Self::String | Self::StringSingle | Self::StringSymbol)
    }

    #[inline]
    pub const fn is_number(self) -> bool {
        matches!(
            self,
            Self::Number | Self::NumberInteger | Self::NumberFloat | Self::NumberHexadecimal
        )
    }

    #[inline]
    pub const fn is_operator(self) -> bool {
        matches!(self, Self::Operator | Self::OperatorComparison)
    }
}
