"""Free-threading safety tests for rsqlparse under Python 3.14t (no-GIL) and standard builds."""

from __future__ import annotations

import sys
import sysconfig
from concurrent.futures import ThreadPoolExecutor

import rsqlparse


def test_gil_remains_disabled_after_import():
    """Importing rsqlparse must not re-enable the GIL on free-threaded builds."""
    if sysconfig.get_config_var("Py_GIL_DISABLED") == 1:
        assert hasattr(sys, "_is_gil_enabled")
        assert sys._is_gil_enabled() is False


def test_concurrent_parse_format_and_split():
    """Exercise parse, parsestream, format, and split concurrently across 8 threads."""
    queries = [
        "select id, name from users where active = 1 order by id desc;",
        "SELECT a, b FROM t1 JOIN t2 ON t1.id = t2.id; SELECT count(*) FROM t1;",
        "/* header */ insert into events (id, kind) values (1, 'click');",
        "UPDATE accounts SET balance = balance + 10 WHERE id = 42;",
    ]

    def worker(worker_id: int) -> None:
        for step in range(40):
            sql = queries[(worker_id + step) % len(queries)]
            stmts = rsqlparse.parse(sql)
            assert len(stmts) >= 1
            assert "".join(str(s) for s in stmts) == sql

            stream_stmts = list(rsqlparse.parsestream(sql))
            assert len(stream_stmts) == len(stmts)

            formatted = rsqlparse.format(
                sql,
                keyword_case="upper",
                reindent=True,
                strip_comments=True,
            )
            assert "/*" not in formatted
            assert formatted.strip() != ""

            parts = rsqlparse.split(sql)
            if "SELECT count(*)" in sql:
                assert len(parts) == 2
            else:
                assert len(parts) == 1

    with ThreadPoolExecutor(max_workers=8) as pool:
        futures = [pool.submit(worker, wid) for wid in range(8)]
        for fut in futures:
            fut.result()

    if sysconfig.get_config_var("Py_GIL_DISABLED") == 1:
        assert sys._is_gil_enabled() is False
