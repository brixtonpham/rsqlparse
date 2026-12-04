# rsqlparse

Zero-dependency, ReDoS-immune O(n) Rust drop-in replacement for Python `sqlparse` via PyO3 + maturin.

## Architecture

- `src/tokens.rs` — compact `TokenKind` (`#[repr(u8)]`) hierarchy matching `sqlparse.tokens`.
- `src/keywords.rs` — sorted static lookup table of all 803 SQL keywords across 9 SQL dialects (`COMMON`, `ORACLE`, `MYSQL`, `PLPGSQL`, `HQL`, `MSACCESS`, `SNOWFLAKE`, `BIGQUERY`, `KEYWORDS`).
- `src/lexer.rs` — hand-written single-pass O(n) deterministic state-machine SQL lexer (no regex engine, no backtracking, O(n) delimited-span pre-pass for dollar quotes and multiline comments).
- `src/splitter.rs` — stack-based O(n) `StatementSplitter` handling `BEGIN`/`DECLARE`/`IF`/`CASE`/`FOR`/`WHILE`/`LOOP`/`END`, `GO`, and parenthesized blocks.
- `src/ast.rs` & `src/grouping.rs` — pure-Rust 25-pass SQL AST grouper with configurable depth (`MAX_GROUPING_DEPTH`) and token count (`MAX_GROUPING_TOKENS`) limits.
- `src/formatter.rs` — pure-Rust SQL formatting pipeline (case folding, string truncation, operator spacing, comment stripping, whitespace normalization, reindent, aligned indent, Python/PHP output escaping, O(n) unquoted newline splitting).
- `src/lib.rs` — `#![forbid(unsafe_code)]`, public Rust library API and `pyo3` (`abi3-py39`) `_core` module.
- `python/rsqlparse/` — drop-in Python package mirroring `sqlparse` (`parse`, `parsestream`, `format`, `split`, `tokens`, `sql`, `lexer`, `keywords`, `formatter`, `filters`, `engine`, `exceptions`, `utils`, `cli`).

## Conventions

- `#![forbid(unsafe_code)]` across the crate.
- Zero non-PyO3 Rust dependencies.
- Keep Python typing 3.9-compatible (`typing.Union`, `typing.Optional`, etc. — no PEP 604 `X | Y` at runtime).
- Keep pytest `ids=` short so Windows path/name limits never break.
- Run `mise run check` before committing: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `maturin develop --release`, `pytest`, and `scripts/attribution-guard.sh files`.
- Git identity: `Brixton Pham <117471232+brixtonpham@users.noreply.github.com>`. Never add AI attribution anywhere.
