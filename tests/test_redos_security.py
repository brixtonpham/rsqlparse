"""ReDoS, O(n) complexity, and 2026 sqlparse CVE security regression tests."""

import time

import pytest

import rsqlparse
from rsqlparse.exceptions import SQLParseError
from rsqlparse.utils import split_unquoted_newlines


class Test2026CVEs:
    """Verify every published 2026 sqlparse security advisory is mitigated in O(n)."""

    @pytest.mark.parametrize(
        "payload",
        [
            "$tag$" * 10_000,
            "$a$$b$" * 5_000,
            "/* " * 10_000,
            "/*+ " * 10_000,
        ],
        ids=["dollar_same", "dollar_alt", "multiline_open", "hint_open"],
    )
    def test_cve_2026_59893_unclosed_delimiters_linear(self, payload):
        t0 = time.perf_counter()
        stmts = rsqlparse.split(payload)
        dt = time.perf_counter() - t0
        assert len(stmts) >= 1
        assert dt < 0.25, f"Unclosed delimiter split took {dt:.3f}s"

    def test_cve_2026_54284_deeply_nested_parens_fast(self):
        sql = "SELECT " + "(" * 1000 + "1" + ")" * 1000
        t0 = time.perf_counter()
        with pytest.raises(SQLParseError, match="Maximum grouping depth exceeded"):
            rsqlparse.parse(sql)
        dt = time.perf_counter() - t0
        assert dt < 0.1, f"Deeply nested parens took {dt:.3f}s"

    def test_cve_2026_54284_deeply_nested_case_fast(self):
        expr = "1"
        for i in range(400):
            expr = f"CASE WHEN x={i} THEN {expr} ELSE NULL END"
        sql = f"SELECT {expr} FROM t"
        t0 = time.perf_counter()
        with pytest.raises(SQLParseError, match="Maximum grouping depth exceeded"):
            rsqlparse.parse(sql)
        dt = time.perf_counter() - t0
        assert dt < 0.1, f"Deeply nested CASE took {dt:.3f}s"

    def test_ghsa_cfqr_cjx5_5jcm_large_tuple_list_bounded(self):
        tuples = ", ".join(f"(1, {i})" for i in range(5_000))
        sql = f"SELECT a, b FROM t WHERE (a, b) IN ({tuples})"
        t0 = time.perf_counter()
        with pytest.raises(SQLParseError, match="Maximum number of tokens exceeded"):
            rsqlparse.format(sql, reindent=True, keyword_case="upper")
        dt = time.perf_counter() - t0
        assert dt < 0.25, f"Large tuple list took {dt:.3f}s"

    def test_ghsa_cfqr_cjx5_5jcm_reasonable_tuple_list_fast(self):
        tuples = ", ".join(f"({i}, {i * 2})" for i in range(1, 101))
        sql = f"SELECT id FROM t WHERE (a, b) IN ({tuples})"
        t0 = time.perf_counter()
        out = rsqlparse.format(sql, reindent=True, keyword_case="upper")
        dt = time.perf_counter() - t0
        assert "SELECT id" in out
        assert "100," in out
        assert "200" in out
        assert dt < 0.25, f"Reasonable tuple list took {dt:.3f}s"

    def test_cve_2026_71491_comment_only_linear(self):
        sql = "-- comment line\n" * 10_000
        t0 = time.perf_counter()
        out = rsqlparse.format(sql, strip_comments=True)
        dt = time.perf_counter() - t0
        assert out == ""
        assert dt < 0.25, f"10k comment-only lines took {dt:.3f}s"

    @pytest.mark.parametrize(
        "payload",
        ["'\\" * 20_000, '"\\' * 20_000],
        ids=["single_quote_bs", "double_quote_bs"],
    )
    def test_ghsa_3r5h_5jcg_gmgg_unterminated_quotes_linear(self, payload):
        t0 = time.perf_counter()
        out = rsqlparse.format(payload)
        dt = time.perf_counter() - t0
        assert len(out) == len(payload)
        assert dt < 0.25, f"Unterminated quotes format took {dt:.3f}s"

        t1 = time.perf_counter()
        lines = split_unquoted_newlines(payload)
        dt_split = time.perf_counter() - t1
        assert len(lines) == 1
        assert dt_split < 0.1, f"split_unquoted_newlines took {dt_split:.3f}s"

    def test_cve_2026_59894_python_and_php_backslash_escaping(self):
        py_out = rsqlparse.format("SELECT '\\'", output_format="python")
        assert py_out == r"sql = 'SELECT \'\\\''"

        php_out = rsqlparse.format('SELECT "\\"', output_format="php")
        assert php_out == r'$sql = "SELECT \"\\\"";'

    def test_cve_2026_112307_php_dollar_escaping(self):
        sql = "SELECT '$var', '${expr}', '{$obj->prop}'"
        php_out = rsqlparse.format(sql, output_format="php")
        assert r"\$var" in php_out
        assert r"\${expr}" in php_out
        assert r"{\$obj->prop}" in php_out


class TestAdversarialLinearity:
    """Additional pathological inputs verifying no backtracking or quadratic blowup."""

    @pytest.mark.parametrize(
        "payload",
        [
            "`" * 20_000,
            "[" * 20_000,
            " " * 20_000 + "SELECT 1",
            "+" * 20_000,
            "=" * 20_000,
            "a" * 20_000,
            "'" + "a" * 20_000,
            '"' + "a" * 20_000,
        ],
        ids=[
            "backticks",
            "brackets",
            "spaces",
            "plus_ops",
            "eq_ops",
            "long_ident",
            "unclosed_sq",
            "unclosed_dq",
        ],
    )
    def test_pathological_lex_and_split_linear(self, payload):
        t0 = time.perf_counter()
        toks = list(rsqlparse.lexer.tokenize(payload))
        stmts = rsqlparse.split(payload)
        dt = time.perf_counter() - t0
        assert len(toks) >= 1
        assert isinstance(stmts, list)
        assert dt < 0.25, f"Pathological input took {dt:.3f}s"

    def test_malformed_groups_no_crash(self):
        for sql in [
            "( as )",
            "SELECT CASE WHEN a = 1 THEN 2",
            "SELECT ) ( ] [",
            "BEGIN; SELECT 1; END;",
            ";;;",
            "",
        ]:
            assert isinstance(rsqlparse.format(sql, reindent=True), str)
            assert isinstance(rsqlparse.format(sql, reindent_aligned=True), str)
            assert isinstance(rsqlparse.parse(sql), tuple)
            assert isinstance(rsqlparse.split(sql), list)
