"""Utility helpers for rsqlparse."""

import itertools
from collections import deque
from contextlib import contextmanager
from typing import Any, Iterator, List, Optional

from rsqlparse._core import split_unquoted_newlines_py


def split_unquoted_newlines(stmt: Any) -> List[str]:
    """Split a string on all unquoted newlines in strict O(n) time."""
    return split_unquoted_newlines_py(str(stmt))


def remove_quotes(val: Optional[str]) -> Optional[str]:
    """Helper that removes surrounding quotes from strings."""
    if val is None:
        return None
    if val[0] in ('"', "'", "`") and val[0] == val[-1]:
        val = val[1:-1]
    return val


def recurse(*cls: Any) -> Any:
    """Function decorator to help with recursion."""

    def wrap(f: Any) -> Any:
        def wrapped_f(tlist: Any) -> None:
            for sgroup in tlist.get_sublists():
                if not isinstance(sgroup, cls):
                    wrapped_f(sgroup)
            f(tlist)

        return wrapped_f

    return wrap


def imt(token: Any, i: Any = None, m: Any = None, t: Any = None) -> bool:
    """Helper function to simplify comparisons Instance, Match and TokenType."""
    if token is None:
        return False
    if i and isinstance(token, i):
        return True
    if m:
        if isinstance(m, list):
            if any(token.match(*pattern) for pattern in m):
                return True
        elif token.match(*m):
            return True
    if t:
        if isinstance(t, list):
            if any(token.ttype in ttype for ttype in t):
                return True
        elif token.ttype in t:
            return True
    return False


def consume(iterator: Iterator[Any], n: Optional[int]) -> None:
    """Advance the iterator n-steps ahead. If n is none, consume entirely."""
    deque(itertools.islice(iterator, n), maxlen=0)


@contextmanager
def offset(filter_: Any, n: int = 0) -> Iterator[None]:
    filter_.offset += n
    yield
    filter_.offset -= n


@contextmanager
def indent(filter_: Any, n: int = 1) -> Iterator[None]:
    filter_.indent += n
    yield
    filter_.indent -= n
