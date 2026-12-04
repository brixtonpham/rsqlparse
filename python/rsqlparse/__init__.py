"""Blazing-fast, zero-dependency, ReDoS-immune O(n) Rust drop-in replacement for sqlparse."""

from typing import IO, Any, Generator, List, Optional, Tuple, Union

from rsqlparse import cli, engine, exceptions, filters, formatter, keywords, lexer, sql, tokens
from rsqlparse._core import format_py, parse_py, split_py
from rsqlparse.lexer import Lexer, decode_input
from rsqlparse.sql import GROUP_CLASSES_BY_ID, _make_token_fast
from rsqlparse.tokens import TOKEN_TYPES_BY_ID

__version__ = "0.1.0"
__all__ = [
    "cli",
    "engine",
    "exceptions",
    "filters",
    "formatter",
    "keywords",
    "lexer",
    "sql",
    "tokens",
    "parse",
    "parsestream",
    "format",
    "split",
]


def _can_use_rust_fast_path() -> bool:
    inst = Lexer._default_instance
    return inst is None or inst._use_rust_fast_path


def parse(
    sql_text: Union[str, bytes, IO[str]], encoding: Optional[str] = None
) -> Tuple[sql.Statement, ...]:
    """Parse sql and return a tuple of statements.

    :param sql_text: A string, bytes, or file-like object containing SQL statements.
    :param encoding: The encoding of the statement (optional).
    :returns: A tuple of :class:`~rsqlparse.sql.Statement` instances.
    """
    if _can_use_rust_fast_path():
        decoded = decode_input(sql_text, encoding)
        return parse_py(
            decoded,
            TOKEN_TYPES_BY_ID,
            _make_token_fast,
            GROUP_CLASSES_BY_ID,
            engine.grouping.MAX_GROUPING_DEPTH,
            engine.grouping.MAX_GROUPING_TOKENS,
        )
    return tuple(parsestream(sql_text, encoding))


def parsestream(
    stream: Union[str, bytes, IO[str]], encoding: Optional[str] = None
) -> Generator[sql.Statement, None, None]:
    """Parse sql statements from a string or file-like object.

    :param stream: A string, bytes, or file-like object.
    :param encoding: The encoding of the stream contents (optional).
    :returns: A generator of :class:`~rsqlparse.sql.Statement` instances.
    """
    if _can_use_rust_fast_path():
        decoded = decode_input(stream, encoding)
        stmts = parse_py(
            decoded,
            TOKEN_TYPES_BY_ID,
            _make_token_fast,
            GROUP_CLASSES_BY_ID,
            engine.grouping.MAX_GROUPING_DEPTH,
            engine.grouping.MAX_GROUPING_TOKENS,
        )
        return (stmt for stmt in stmts)

    stack = engine.FilterStack()
    stack.enable_grouping()
    return stack.run(stream, encoding)


def format(
    sql_text: Union[str, bytes, IO[str]],
    encoding: Optional[str] = None,
    **options: Any,
) -> str:
    """Format *sql_text* according to *options*.

    :returns: The formatted SQL statement as string.
    """
    validated = formatter.validate_options(dict(options))
    if validated.get("right_margin"):
        raise NotImplementedError

    if _can_use_rust_fast_path():
        decoded = decode_input(sql_text, encoding)
        return format_py(
            decoded,
            keyword_case=validated.get("keyword_case"),
            identifier_case=validated.get("identifier_case"),
            output_format=validated.get("output_format"),
            strip_comments=bool(validated.get("strip_comments", False)),
            use_space_around_operators=bool(
                validated.get("use_space_around_operators", False)
            ),
            strip_whitespace=bool(validated.get("strip_whitespace", False)),
            truncate_strings=validated.get("truncate_strings"),
            truncate_char=validated.get("truncate_char", "[...]"),
            reindent=bool(validated.get("reindent", False)),
            reindent_aligned=bool(validated.get("reindent_aligned", False)),
            indent_after_first=bool(validated.get("indent_after_first", False)),
            indent_columns=bool(validated.get("indent_columns", False)),
            indent_tabs=bool(validated.get("indent_tabs", False)),
            indent_width=int(validated.get("indent_width", 2)),
            wrap_after=int(validated.get("wrap_after", 0)),
            comma_first=bool(validated.get("comma_first", False)),
            compact=bool(validated.get("compact", False)),
            max_depth=engine.grouping.MAX_GROUPING_DEPTH,
            max_tokens=engine.grouping.MAX_GROUPING_TOKENS,
        )

    stack = engine.FilterStack()
    stack = formatter.build_filter_stack(stack, validated)
    stack.postprocess.append(filters.SerializerUnicode())
    return "".join(stack.run(sql_text, encoding))


def split(
    sql_text: Union[str, bytes, IO[str]],
    encoding: Optional[str] = None,
    strip_semicolon: bool = False,
) -> List[str]:
    """Split *sql_text* into single statements.

    :param sql_text: A string, bytes, or file-like object containing SQL statements.
    :param encoding: The encoding of the statement (optional).
    :param strip_semicolon: If True, remove trailing semicolons (default: False).
    :returns: A list of strings.
    """
    if _can_use_rust_fast_path():
        decoded = decode_input(sql_text, encoding)
        return split_py(decoded, strip_semicolon)

    stack = engine.FilterStack(strip_semicolon=strip_semicolon)
    return [str(stmt).strip() for stmt in stack.run(sql_text, encoding)]
