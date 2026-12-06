"""Drop-in API compatibility tests for rsqlparse (Python 3.9+ / Windows safe)."""

import io
import types

import pytest

import rsqlparse
from rsqlparse import cli, lexer, sql, tokens as T
from rsqlparse.exceptions import SQLParseError


class TestSplit:
    def test_basic_and_strip_semicolon(self):
        s = "SELECT 1; SELECT 2; "
        assert rsqlparse.split(s) == ["SELECT 1;", "SELECT 2;"]
        assert rsqlparse.split(s, strip_semicolon=True) == ["SELECT 1", "SELECT 2"]

    def test_empty_and_whitespace(self):
        assert rsqlparse.split("") == []
        assert rsqlparse.split("   \n\t  ") == []

    def test_bytes_and_encoding(self):
        raw = "SELECT 'héllo'; SELECT 2;".encode("utf-8")
        assert rsqlparse.split(raw) == ["SELECT 'héllo';", "SELECT 2;"]
        cp1251 = "SELECT 'привет';".encode("cp1251")
        assert rsqlparse.split(cp1251, encoding="cp1251") == ["SELECT 'привет';"]

    def test_stream_input(self):
        buf = io.StringIO("SELECT 1;\nSELECT 2;")
        assert rsqlparse.split(buf) == ["SELECT 1;", "SELECT 2;"]

    def test_nested_begin_end_and_transaction(self):
        proc = (
            "CREATE PROCEDURE p() BEGIN "
            "IF x = 1 THEN SELECT 1; END IF; "
            "FOR i IN 1..3 LOOP SELECT i; END LOOP; "
            "END; "
            "SELECT 2;"
        )
        stmts = rsqlparse.split(proc)
        assert len(stmts) == 2
        assert stmts[0].startswith("CREATE PROCEDURE")
        assert stmts[1] == "SELECT 2;"

        txn = "BEGIN TRANSACTION; INSERT INTO t VALUES (1); COMMIT;"
        assert rsqlparse.split(txn) == [
            "BEGIN TRANSACTION;",
            "INSERT INTO t VALUES (1);",
            "COMMIT;",
        ]

    def test_dollar_quoted_function_and_go(self):
        psql = "CREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql; SELECT f();"
        assert len(rsqlparse.split(psql)) == 2

        tsql = "SELECT 1\nGO\nSELECT 2\nGO 2\nSELECT 3"
        assert len(rsqlparse.split(tsql)) == 3


class TestFormat:
    @pytest.mark.parametrize(
        "case,expected",
        [
            ("upper", "SELECT a FROM foo"),
            ("lower", "select a from foo"),
            ("capitalize", "Select a From foo"),
        ],
        ids=["kw_upper", "kw_lower", "kw_cap"],
    )
    def test_keyword_case(self, case, expected):
        assert rsqlparse.format("SeLeCt a FrOm foo", keyword_case=case) == expected

    def test_identifier_case_preserves_quoted(self):
        assert (
            rsqlparse.format('select a, "Mixed" from t', identifier_case="upper")
            == 'select A, "Mixed" from T'
        )

    def test_strip_comments_and_preserve_hints(self):
        q = "select /*+ INDEX(t idx) */ * -- trailing\nfrom t /* block */ where x = 1"
        res = rsqlparse.format(q, strip_comments=True)
        assert "/*+ INDEX(t idx) */" in res
        assert "trailing" not in res
        assert "block" not in res
        assert "\nfrom t" in res

    def test_reindent_and_options(self):
        q = "select a, b, c from users where id = 1 and active = 1 order by a desc"
        res = rsqlparse.format(q, reindent=True, keyword_case="upper")
        assert res == (
            "SELECT a,\n"
            "       b,\n"
            "       c\n"
            "FROM users\n"
            "WHERE id = 1\n"
            "  AND active = 1\n"
            "ORDER BY a DESC"
        )

    def test_comma_first_and_indent_columns(self):
        q = "select a, b from t"
        cf = rsqlparse.format(q, reindent=True, comma_first=True)
        assert "\n     , b" in cf

        ic = rsqlparse.format(q, indent_columns=True, indent_width=4)
        assert "select\n    a,\n    b\nfrom t" == ic

    def test_reindent_aligned(self):
        q = "select a, b from foo where c = 1 and d = 2"
        res = rsqlparse.format(q, reindent_aligned=True)
        assert res == "select a,\n       b\n  from foo\n where c = 1\n   and d = 2"

    def test_use_space_around_operators_and_truncate(self):
        assert (
            rsqlparse.format("select a+b*2 from t where x=1", use_space_around_operators=True)
            == "select a + b * 2 from t where x = 1"
        )
        assert (
            rsqlparse.format("select 'abcdefghij'", truncate_strings=4, truncate_char="...")
            == "select 'abcd...'"
        )

    def test_output_format_python_and_php(self):
        assert (
            rsqlparse.format("select 1", output_format="python")
            == "sql = 'select 1'"
        )
        assert (
            rsqlparse.format("select 1", output_format="php")
            == '$sql = "select 1";'
        )

    def test_invalid_options_raise(self):
        with pytest.raises(SQLParseError):
            rsqlparse.format("select 1", keyword_case="bogus")
        with pytest.raises(SQLParseError):
            rsqlparse.format("select 1", indent_width=0)
        with pytest.raises(SQLParseError):
            rsqlparse.format("select 1", truncate_strings=1)
        with pytest.raises(NotImplementedError):
            rsqlparse.format("select 1", right_margin=80)


class TestParseAndAST:
    def test_statement_types(self):
        assert rsqlparse.parse("SELECT 1")[0].get_type() == "SELECT"
        assert rsqlparse.parse("INSERT INTO t VALUES (1)")[0].get_type() == "INSERT"
        assert rsqlparse.parse("CREATE TABLE t (id int)")[0].get_type() == "CREATE"
        assert rsqlparse.parse("WITH cte AS (SELECT 1) SELECT * FROM cte")[0].get_type() == "SELECT"
        assert rsqlparse.parse("foo bar")[0].get_type() == "UNKNOWN"

    def test_parsestream_returns_generator(self):
        gen = rsqlparse.parsestream("SELECT 1; SELECT 2;")
        assert isinstance(gen, types.GeneratorType)
        stmts = list(gen)
        assert len(stmts) == 2
        assert str(stmts[0]).strip() == "SELECT 1;"

    def test_ast_node_types_and_helpers(self):
        stmt = rsqlparse.parse(
            "SELECT schema.tbl.col AS alias1, COUNT(x) OVER (PARTITION BY y), "
            "CASE WHEN a = 1 THEN 'yes' ELSE 'no' END, DATE '2026-01-01', arr[0] "
            "FROM tbl WHERE a = 1 AND b + 2 > 3"
        )[0]
        assert isinstance(stmt, sql.Statement)

        sublists = list(stmt.get_sublists())
        ident_list = next(s for s in sublists if isinstance(s, sql.IdentifierList))
        idents = list(ident_list.get_identifiers())

        first_id = idents[0]
        assert isinstance(first_id, sql.Identifier)
        assert first_id.get_parent_name() == "schema"
        assert first_id.get_real_name() == "col"
        assert first_id.get_alias() == "alias1"
        assert first_id.get_name() == "alias1"
        assert first_id.has_alias() is True

        func = idents[1]
        assert isinstance(func, sql.Function)
        assert func.get_window() is not None
        assert len(list(func.get_parameters())) == 1

        case_node = idents[2]
        assert isinstance(case_node, sql.Case)
        assert len(case_node.get_cases(skip_ws=True)) == 2

        typed_lit = next(s for s in sublists if isinstance(s, sql.TypedLiteral))
        assert str(typed_lit) == "DATE '2026-01-01'"

        arr = next(
            s
            for s in sublists
            if isinstance(s, sql.Identifier) and list(s.get_array_indices())
        )
        assert len(list(arr.get_array_indices())) == 1

        where = next(s for s in sublists if isinstance(s, sql.Where))
        comps = [s for s in where.get_sublists() if isinstance(s, sql.Comparison)]
        assert len(comps) == 2
        assert isinstance(comps[1].left, sql.Operation)

    def test_token_hierarchy_and_ancestry(self):
        assert T.DML in T.Keyword
        assert T.Comparison in T.Operator
        assert T.Newline in T.Whitespace
        assert T.String.Single in T.Literal

        stmt = rsqlparse.parse("SELECT (a + b)")[0]
        tok = stmt.get_token_at_offset(8)
        assert tok is not None
        assert tok.value == "a"
        assert tok.within(sql.Parenthesis)
        assert tok.has_ancestor(stmt)

    def test_custom_lexer_fallback(self):
        lex = lexer.Lexer.get_default_instance()
        try:
            lex.add_keywords({"FOOBAR_CUSTOM": T.Keyword})
            toks = list(lexer.tokenize("FOOBAR_CUSTOM 1"))
            assert toks[0] == (T.Keyword, "FOOBAR_CUSTOM")
        finally:
            lex.default_initialization()
        assert lex._use_rust_fast_path is True

    def test_invalid_input_type(self):
        with pytest.raises(TypeError):
            rsqlparse.parse(12345)  # type: ignore[arg-type]

    def test_sql_keyword_argument_compat(self):
        assert rsqlparse.format(sql="select 1;", keyword_case="upper") == "SELECT 1;"
        assert rsqlparse.split(sql="SELECT 1; SELECT 2;") == ["SELECT 1;", "SELECT 2;"]
        stmts = rsqlparse.parse(sql="SELECT 1;")
        assert len(stmts) == 1
        assert str(stmts[0]) == "SELECT 1;"

    def test_identifier_case_skips_builtin_types_and_placeholders(self):
        q = "CREATE TABLE `orders` (`id` BIGINT UNSIGNED NOT NULL);"
        assert rsqlparse.format(q, identifier_case="lower") == q

        q_mixed = "CREATE TABLE `Orders` (`ID` BIGINT UNSIGNED NOT NULL);"
        assert (
            rsqlparse.format(q_mixed, identifier_case="lower")
            == "CREATE TABLE `orders` (`id` BIGINT UNSIGNED NOT NULL);"
        )

        assert (
            rsqlparse.format("SELECT :foo, %s, col FROM tbl", identifier_case="upper")
            == "SELECT :foo, %s, COL FROM TBL"
        )

    @pytest.mark.parametrize(
        "col",
        ["day", "type", "month", "year"],
    )
    def test_reindent_order_by_keyword_named_columns(self, col):
        q = f"select {col}, b from t order by {col} desc, b desc;"
        upper = col.upper()
        expected = f"SELECT {upper},\n       b\nFROM t\nORDER BY {upper} DESC, b DESC;"
        assert rsqlparse.format(q, reindent=True, keyword_case="upper") == expected

    def test_reindent_order_by_builtin_and_regular_columns(self):
        assert (
            rsqlparse.format(
                "select date, b from t order by date desc, b desc;",
                reindent=True,
                keyword_case="upper",
            )
            == "SELECT date, b\nFROM t\nORDER BY date DESC, b DESC;"
        )
        assert (
            rsqlparse.format(
                "select status, b from t order by status desc, b desc;",
                reindent=True,
                keyword_case="upper",
            )
            == "SELECT status,\n       b\nFROM t\nORDER BY status DESC,\n         b DESC;"
        )


class TestCLI:
    def test_cli_format_file_and_inplace_error_preserves_file(self, tmp_path):
        sql_file = tmp_path / "query.sql"
        sql_file.write_text("select a from b\n", encoding="utf-8")
        out_file = tmp_path / "out.sql"

        rc = cli.main(["-k", "upper", "-o", str(out_file), str(sql_file)])
        assert rc == 0
        assert out_file.read_text(encoding="utf-8") == "SELECT a FROM b\n"

        # Exceeding depth limit with --in-place must NOT truncate the source file.
        deep = "SELECT " + "(" * 200 + "1" + ")" * 200
        bad_file = tmp_path / "deep.sql"
        bad_file.write_text(deep, encoding="utf-8")
        rc_err = cli.main(["--in-place", "-r", str(bad_file)])
        assert rc_err == 1
        assert bad_file.read_text(encoding="utf-8") == deep
