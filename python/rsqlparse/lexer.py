"""SQL Lexer backed by the pure-Rust O(n) state-machine lexer."""

import re
from io import TextIOBase
from threading import Lock
from typing import Any, Iterator, Optional, Tuple, Union

from rsqlparse import keywords, tokens
from rsqlparse._core import tokenize_py
from rsqlparse.utils import consume


def decode_input(text: Union[str, bytes, TextIOBase], encoding: Optional[str] = None) -> str:
    """Normalize text, bytes, or file-like objects to `str` matching `sqlparse`."""
    if isinstance(text, TextIOBase):
        text = text.read()

    if isinstance(text, str):
        return text
    if isinstance(text, bytes):
        if encoding:
            return text.decode(encoding)
        try:
            return text.decode("utf-8")
        except UnicodeDecodeError:
            return text.decode("unicode-escape")
    raise TypeError(f"Expected text or file-like object, got {type(text)!r}")


class Lexer:
    """Configurable SQL Lexer with a pure-Rust default fast path."""

    _default_instance = None
    _lock = Lock()

    def __init__(self) -> None:
        self._SQL_REGEX = []
        self._keywords = []
        self._use_rust_fast_path = False

    @classmethod
    def get_default_instance(cls) -> "Lexer":
        with cls._lock:
            if cls._default_instance is None:
                cls._default_instance = cls()
                cls._default_instance.default_initialization()
        return cls._default_instance

    def default_initialization(self) -> None:
        self.clear()
        self.set_SQL_REGEX(keywords.SQL_REGEX)
        self.add_keywords(keywords.KEYWORDS_COMMON)
        self.add_keywords(keywords.KEYWORDS_ORACLE)
        self.add_keywords(keywords.KEYWORDS_MYSQL)
        self.add_keywords(keywords.KEYWORDS_PLPGSQL)
        self.add_keywords(keywords.KEYWORDS_HQL)
        self.add_keywords(keywords.KEYWORDS_MSACCESS)
        self.add_keywords(keywords.KEYWORDS_SNOWFLAKE)
        self.add_keywords(keywords.KEYWORDS_BIGQUERY)
        self.add_keywords(keywords.KEYWORDS)
        self._use_rust_fast_path = True

    def clear(self) -> None:
        self._SQL_REGEX = []
        self._keywords = []
        self._use_rust_fast_path = False

    def set_SQL_REGEX(self, SQL_REGEX: Any) -> None:
        flags = re.IGNORECASE | re.UNICODE
        self._SQL_REGEX = [(re.compile(rx, flags).match, tt) for rx, tt in SQL_REGEX]
        self._use_rust_fast_path = False

    def add_keywords(self, kw_dict: Any) -> None:
        self._keywords.append(kw_dict)
        self._use_rust_fast_path = False

    def is_keyword(self, value: str) -> Tuple[Any, str]:
        val = value.upper()
        for kwdict in self._keywords:
            if val in kwdict:
                return kwdict[val], value
        return tokens.Name, value

    def get_tokens(
        self, text: Union[str, bytes, TextIOBase], encoding: Optional[str] = None
    ) -> Iterator[Tuple[Any, str]]:
        decoded = decode_input(text, encoding)

        if self._use_rust_fast_path:
            yield from tokenize_py(decoded, tokens.TOKEN_TYPES_BY_ID)
            return

        delimited_spans = keywords.find_delimited_spans(decoded)
        span_openers = delimited_spans.openers

        iterable = enumerate(decoded)
        for pos, char in iterable:
            if pos in span_openers:
                resolved = delimited_spans.resolve(pos)
                if resolved is not None:
                    end, ttype = resolved
                    yield ttype, decoded[pos:end]
                    consume(iterable, end - pos - 1)
                    continue

            for rexmatch, action in self._SQL_REGEX:
                m = rexmatch(decoded, pos)
                if not m:
                    continue
                if isinstance(action, tokens._TokenType):
                    yield action, m.group()
                elif action is keywords.PROCESS_AS_KEYWORD:
                    yield self.is_keyword(m.group())
                consume(iterable, m.end() - pos - 1)
                break
            else:
                yield tokens.Error, char


def tokenize(
    sql: Union[str, bytes, TextIOBase], encoding: Optional[str] = None
) -> Iterator[Tuple[Any, str]]:
    """Tokenize *sql* and return an iterator of ``(token type, value)`` tuples."""
    return Lexer.get_default_instance().get_tokens(sql, encoding)
