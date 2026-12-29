//! `rsqlparse`: zero-dependency, ReDoS-immune O(n) Rust drop-in replacement for `sqlparse`.

#![forbid(unsafe_code)]

pub mod ast;
pub mod formatter;
pub mod grouping;
pub mod keywords;
pub mod lexer;
pub mod splitter;
pub mod tokens;

use ast::{GroupKind, Node};
use grouping::{group, GroupingLimits, ParseError};
use lexer::tokenize;
use splitter::split_token_ranges;

/// Parse SQL text into grouped `Statement` AST nodes in pure Rust.
pub fn parse_sql(text: &str, limits: GroupingLimits) -> Result<Vec<Node>, ParseError> {
    let lexed = tokenize(text);
    if lexed.is_empty() {
        return Ok(Vec::new());
    }
    let ranges = split_token_ranges(&lexed, |t| (t.kind, t.value));
    let mut statements = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        let nodes: Vec<Node> = lexed[start..end]
            .iter()
            .map(|t| Node::Token {
                kind: t.kind,
                value: t.value.to_string(),
            })
            .collect();
        let mut stmt = Node::Group {
            kind: GroupKind::Statement,
            tokens: nodes,
        };
        group(&mut stmt, limits)?;
        statements.push(stmt);
    }
    Ok(statements)
}

#[cfg(feature = "python")]
mod py_bindings {
    use super::*;
    use crate::formatter::{
        format_sql as rust_format_sql, split_unquoted_newlines, CaseMode, FormatOptions,
        OutputFormat,
    };
    use crate::splitter::split_sql;
    use pyo3::exceptions::PyValueError;
    use pyo3::prelude::*;
    use pyo3::types::{PyList, PyString, PyTuple};

    fn parse_case_mode(s: Option<&str>) -> PyResult<Option<CaseMode>> {
        match s {
            None => Ok(None),
            Some("upper") => Ok(Some(CaseMode::Upper)),
            Some("lower") => Ok(Some(CaseMode::Lower)),
            Some("capitalize") => Ok(Some(CaseMode::Capitalize)),
            Some(other) => Err(PyValueError::new_err(format!("Invalid case mode: {other}"))),
        }
    }

    fn parse_output_format(s: Option<&str>) -> PyResult<Option<OutputFormat>> {
        match s {
            None => Ok(None),
            Some("sql") => Ok(Some(OutputFormat::Sql)),
            Some("python") => Ok(Some(OutputFormat::Python)),
            Some("php") => Ok(Some(OutputFormat::Php)),
            Some(other) => Err(PyValueError::new_err(format!(
                "Invalid output format: {other}"
            ))),
        }
    }

    fn to_sql_parse_error(py: Python<'_>, err: ParseError) -> PyErr {
        match py
            .import("rsqlparse.exceptions")
            .and_then(|m| m.getattr("SQLParseError"))
            .and_then(|cls| cls.call1((err.0.as_str(),)))
        {
            Ok(exc) => PyErr::from_value(exc),
            Err(_) => PyValueError::new_err(err.0),
        }
    }

    /// Tokenize SQL into a list of `(ttype, value)` tuples using pre-resolved `token_types`.
    #[pyfunction]
    fn tokenize_py<'py>(
        py: Python<'py>,
        sql: &str,
        token_types: &Bound<'py, PyTuple>,
    ) -> PyResult<Bound<'py, PyList>> {
        let tokens = py.detach(|| {
            tokenize(sql)
                .into_iter()
                .map(|t| (t.kind.as_u8(), t.value.to_string()))
                .collect::<Vec<_>>()
        });

        let mut items = Vec::with_capacity(tokens.len());
        for (kind_id, val) in tokens {
            let ttype = token_types.get_item(kind_id as usize)?;
            let py_val = PyString::new(py, &val);
            let pair = PyTuple::new(py, [ttype.as_any(), py_val.as_any()])?;
            items.push(pair);
        }
        PyList::new(py, items)
    }

    /// Pure-Rust `split(sql, strip_semicolon=False)`.
    #[pyfunction]
    #[pyo3(signature = (sql, strip_semicolon = false))]
    fn split_py(py: Python<'_>, sql: &str, strip_semicolon: bool) -> Vec<String> {
        py.detach(|| split_sql(sql, strip_semicolon))
    }

    /// Pure-Rust O(n) `split_unquoted_newlines(text)`.
    #[pyfunction]
    fn split_unquoted_newlines_py(py: Python<'_>, text: &str) -> Vec<String> {
        py.detach(|| {
            split_unquoted_newlines(text)
                .into_iter()
                .map(str::to_string)
                .collect()
        })
    }

    /// Pure-Rust `format(sql, **validated_options)`.
    #[pyfunction]
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (
        sql,
        keyword_case = None,
        identifier_case = None,
        output_format = None,
        strip_comments = false,
        use_space_around_operators = false,
        strip_whitespace = false,
        truncate_strings = None,
        truncate_char = "[...]",
        reindent = false,
        reindent_aligned = false,
        indent_after_first = false,
        indent_columns = false,
        indent_tabs = false,
        indent_width = 2,
        wrap_after = 0,
        comma_first = false,
        compact = false,
        max_depth = Some(100),
        max_tokens = Some(10000),
    ))]
    fn format_py(
        py: Python<'_>,
        sql: &str,
        keyword_case: Option<&str>,
        identifier_case: Option<&str>,
        output_format: Option<&str>,
        strip_comments: bool,
        use_space_around_operators: bool,
        strip_whitespace: bool,
        truncate_strings: Option<usize>,
        truncate_char: &str,
        reindent: bool,
        reindent_aligned: bool,
        indent_after_first: bool,
        indent_columns: bool,
        indent_tabs: bool,
        indent_width: usize,
        wrap_after: usize,
        comma_first: bool,
        compact: bool,
        max_depth: Option<usize>,
        max_tokens: Option<usize>,
    ) -> PyResult<String> {
        let opts = FormatOptions {
            keyword_case: parse_case_mode(keyword_case)?,
            identifier_case: parse_case_mode(identifier_case)?,
            output_format: parse_output_format(output_format)?,
            strip_comments,
            use_space_around_operators,
            strip_whitespace,
            truncate_strings,
            truncate_char: truncate_char.to_string(),
            reindent,
            reindent_aligned,
            indent_after_first,
            indent_columns,
            indent_tabs,
            indent_width,
            wrap_after,
            comma_first,
            compact,
        };
        let limits = GroupingLimits {
            max_depth,
            max_tokens,
        };
        py.detach(|| rust_format_sql(sql, &opts, limits))
            .map_err(|e| to_sql_parse_error(py, e))
    }

    fn materialize_node<'py>(
        py: Python<'py>,
        node: &Node,
        token_types: &Bound<'py, PyTuple>,
        make_token: &Bound<'py, PyAny>,
        group_classes: &Bound<'py, PyTuple>,
    ) -> PyResult<Bound<'py, PyAny>> {
        match node {
            Node::Token { kind, value } => {
                let ttype = token_types.get_item(kind.as_u8() as usize)?;
                let py_val = PyString::new(py, value);
                let is_kw = kind.is_keyword();
                let is_ws = kind.is_whitespace();
                let is_nl = kind.is_newline();
                make_token.call1((ttype, py_val, is_kw, is_ws, is_nl))
            }
            Node::Group { kind, tokens } => {
                let mut py_children = Vec::with_capacity(tokens.len());
                for child in tokens {
                    py_children.push(materialize_node(
                        py,
                        child,
                        token_types,
                        make_token,
                        group_classes,
                    )?);
                }
                let children_list = PyList::new(py, py_children)?;
                let cls = group_classes.get_item(kind.as_u8() as usize)?;
                cls.call1((children_list,))
            }
        }
    }

    /// Parse SQL in pure Rust (lex + split + 25-pass grouping) and materialize Python AST Statements.
    #[pyfunction]
    #[pyo3(signature = (sql, token_types, make_token, group_classes, max_depth = Some(100), max_tokens = Some(10000)))]
    fn parse_py<'py>(
        py: Python<'py>,
        sql: &str,
        token_types: &Bound<'py, PyTuple>,
        make_token: &Bound<'py, PyAny>,
        group_classes: &Bound<'py, PyTuple>,
        max_depth: Option<usize>,
        max_tokens: Option<usize>,
    ) -> PyResult<Bound<'py, PyTuple>> {
        let limits = GroupingLimits {
            max_depth,
            max_tokens,
        };
        let stmts = py
            .detach(|| parse_sql(sql, limits))
            .map_err(|e| to_sql_parse_error(py, e))?;

        let mut py_stmts = Vec::with_capacity(stmts.len());
        for stmt in &stmts {
            py_stmts.push(materialize_node(
                py,
                stmt,
                token_types,
                make_token,
                group_classes,
            )?);
        }
        PyTuple::new(py, py_stmts)
    }

    #[pymodule(gil_used = false)]
    fn _core(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add_function(wrap_pyfunction!(tokenize_py, m)?)?;
        m.add_function(wrap_pyfunction!(split_py, m)?)?;
        m.add_function(wrap_pyfunction!(split_unquoted_newlines_py, m)?)?;
        m.add_function(wrap_pyfunction!(format_py, m)?)?;
        m.add_function(wrap_pyfunction!(parse_py, m)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formatter::{
        format_sql as rust_format_sql, split_unquoted_newlines, CaseMode, FormatOptions,
    };
    use crate::splitter::split_sql;
    use crate::tokens::TokenKind;

    #[test]
    fn test_basic_tokenize() {
        let toks = tokenize("SELECT a, b FROM users WHERE id = 1;");
        assert_eq!(toks[0].kind, TokenKind::KeywordDml);
        assert_eq!(toks[0].value, "SELECT");
        assert_eq!(toks.last().map(|t| t.value), Some(";"));
    }

    #[test]
    fn test_basic_split() {
        let res = split_sql("SELECT 1; SELECT 2;", false);
        assert_eq!(res, vec!["SELECT 1;", "SELECT 2;"]);

        let res_stripped = split_sql("SELECT 1; SELECT 2;", true);
        assert_eq!(res_stripped, vec!["SELECT 1", "SELECT 2"]);
    }

    #[test]
    fn test_basic_format() {
        let opts = FormatOptions {
            keyword_case: Some(CaseMode::Upper),
            reindent: true,
            strip_whitespace: true,
            ..FormatOptions::default()
        };
        let out = rust_format_sql(
            "select a, b from users where id = 1",
            &opts,
            GroupingLimits::default(),
        )
        .expect("format should succeed");
        assert_eq!(out, "SELECT a,\n       b\nFROM users\nWHERE id = 1");
    }

    #[test]
    fn test_redos_unclosed_dollar_quotes_and_comments_linear() {
        let payload_dollar = "$a$".repeat(5_000);
        let toks = tokenize(&payload_dollar);
        assert!(!toks.is_empty());

        let payload_comment = "/* ".repeat(5_000);
        let toks2 = tokenize(&payload_comment);
        assert!(!toks2.is_empty());

        let payload_quotes = "'\\".repeat(20_000);
        let lines = split_unquoted_newlines(&payload_quotes);
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn test_deeply_nested_parens_rejected_fast() {
        let sql = format!("SELECT {}1{}", "(".repeat(200), ")".repeat(200));
        let err = parse_sql(&sql, GroupingLimits::default()).expect_err("should hit depth limit");
        assert!(err.0.contains("Maximum grouping depth exceeded"));
    }

    #[test]
    fn test_identifier_case_preserves_builtin_types_and_placeholders() {
        let opts_lower = FormatOptions {
            identifier_case: Some(CaseMode::Lower),
            ..FormatOptions::default()
        };
        let out = rust_format_sql(
            "CREATE TABLE `Orders` (`ID` BIGINT UNSIGNED NOT NULL);",
            &opts_lower,
            GroupingLimits::default(),
        )
        .expect("format should succeed");
        assert_eq!(
            out,
            "CREATE TABLE `orders` (`id` BIGINT UNSIGNED NOT NULL);"
        );

        let opts_upper = FormatOptions {
            identifier_case: Some(CaseMode::Upper),
            ..FormatOptions::default()
        };
        let out_ph = rust_format_sql(
            "SELECT :foo, %s, col FROM tbl",
            &opts_upper,
            GroupingLimits::default(),
        )
        .expect("format should succeed");
        assert_eq!(out_ph, "SELECT :foo, %s, COL FROM TBL");
    }

    #[test]
    fn test_reindent_order_by_keyword_named_column() {
        let opts = FormatOptions {
            keyword_case: Some(CaseMode::Upper),
            reindent: true,
            ..FormatOptions::default()
        };
        let out = rust_format_sql(
            "select day, b from t order by day desc, b desc;",
            &opts,
            GroupingLimits::default(),
        )
        .expect("format should succeed");
        assert_eq!(
            out,
            "SELECT DAY,\n       b\nFROM t\nORDER BY DAY DESC, b DESC;"
        );
    }
}
