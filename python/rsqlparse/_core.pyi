from typing import Any, Callable, List, Optional, Tuple

def tokenize_py(sql: str, token_types: Tuple[Any, ...]) -> List[Tuple[Any, str]]: ...
def split_py(sql: str, strip_semicolon: bool = False) -> List[str]: ...
def split_unquoted_newlines_py(text: str) -> List[str]: ...
def format_py(
    sql: str,
    keyword_case: Optional[str] = None,
    identifier_case: Optional[str] = None,
    output_format: Optional[str] = None,
    strip_comments: bool = False,
    use_space_around_operators: bool = False,
    strip_whitespace: bool = False,
    truncate_strings: Optional[int] = None,
    truncate_char: str = "[...]",
    reindent: bool = False,
    reindent_aligned: bool = False,
    indent_after_first: bool = False,
    indent_columns: bool = False,
    indent_tabs: bool = False,
    indent_width: int = 2,
    wrap_after: int = 0,
    comma_first: bool = False,
    compact: bool = False,
    max_depth: Optional[int] = 100,
    max_tokens: Optional[int] = 10000,
) -> str: ...
def parse_py(
    sql: str,
    token_types: Tuple[Any, ...],
    make_token: Callable[..., Any],
    group_classes: Tuple[Any, ...],
    max_depth: Optional[int] = 100,
    max_tokens: Optional[int] = 10000,
) -> Tuple[Any, ...]: ...
