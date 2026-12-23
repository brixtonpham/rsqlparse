# rsqlparse

[![PyPI version](https://img.shields.io/pypi/v/rsqlparse.svg)](https://pypi.org/project/rsqlparse/)
[![PyPI downloads/month](https://img.shields.io/pypi/dm/rsqlparse.svg)](https://pypistats.org/packages/rsqlparse)
[![Total downloads](https://static.pepy.tech/badge/rsqlparse)](https://pepy.tech/projects/rsqlparse)
[![License: BSD-3-Clause](https://img.shields.io/badge/license-BSD--3--Clause-blue.svg)](https://github.com/brixtonpham/rsqlparse/blob/main/LICENSE)
[![Python 3.9–3.14 (abi3)](https://img.shields.io/badge/python-3.9%E2%80%933.14%20(abi3)-blue.svg)](https://github.com/brixtonpham/rsqlparse/blob/main/pyproject.toml)
[![Rust: zero unsafe](https://img.shields.io/badge/rust-forbid(unsafe__code)-orange.svg)](https://github.com/brixtonpham/rsqlparse/blob/main/src/lib.rs)
[![Upstream Compatibility](https://img.shields.io/badge/upstream%20tests-537%2F537%20(100%25)-brightgreen.svg)](https://github.com/brixtonpham/rsqlparse#upstream-compatibility)

**A zero-dependency, ReDoS-immune O(n) Rust drop-in replacement for [`sqlparse`](https://github.com/andialbrecht/sqlparse).**

Upstream `sqlparse` (129.6M PyPI downloads/month) entered **end-of-maintenance** with v0.6.1 after a wave of 2026 DoS, ReDoS, and O(n²) security advisories. `rsqlparse` replaces the regex-driven lexer, statement splitter, 25-pass AST grouper, and SQL formatter with a hand-written linear-time Rust state machine (`#![forbid(unsafe_code)]`, zero non-PyO3 Cargo dependencies, `abi3-py39` wheels supporting Python 3.9–3.14):

- **Up to 78x faster** `split()`, **62–71x faster** `format()`, and **17x faster** `parse()` on real-world SQL workloads
- **Up to 75x smaller peak Python heap** on `format()` (zero intermediate Python `Token` or `TokenList` allocations)
- **Sub-millisecond O(n) immunity** against all 6 published 2026 `sqlparse` DoS/ReDoS/injection CVEs (up to **208x faster**)
- **537 / 537 (100%) pass rate** on upstream `andialbrecht/sqlparse`'s full test suite (all 10 test modules)

---

## Install & 1-Line Drop-In Swap

```bash
pip install rsqlparse
# or
uv add rsqlparse
```

Swap one import line — zero other code changes:

```python
import rsqlparse as sqlparse

# Split multi-statement SQL migrations (pure Rust, zero Python Token allocation)
stmts = sqlparse.split("SELECT 1; CREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN 1; END; $$ LANGUAGE plpgsql;")

# Format SQL end-to-end in Rust (returns a single str)
pretty = sqlparse.format(
    "select u.id, u.name from users u where u.active = 1 and u.role = 'admin'",
    reindent=True,
    keyword_case="upper",
    strip_comments=True,
)

# Full sqlparse.sql AST compatibility (Statement, Identifier, Where, Comparison, Function, ...)
stmt = sqlparse.parse("SELECT a.col AS alias1 FROM tbl a WHERE a.id = 42")[0]
assert stmt.get_type() == "SELECT"
```

---

## Benchmarks

Measured against upstream `sqlparse` v0.6.1 on Apple Silicon (`Darwin arm64`, Python 3.14.10, `--release` LTO build). Every workload asserts **exact output equality** (including full recursive AST equivalence for `parse()`) before timing. Reproduce locally with `python benchmarks/bench.py`.

### Real-World SQL Speed (median latency, lower is better)

| Workload | Input Size | `sqlparse` (Python) | `rsqlparse` (Rust) | Speedup |
|---|---:|---:|---:|---:|
| `split()` — 270-statement migration script | 50.2 KB | 34.23 ms | **0.44 ms** | **78.2x** |
| `format(keyword_case='upper', strip_comments=True)` | 13.4 KB | 47.46 ms | **0.67 ms** | **71.2x** |
| `format(reindent=True, keyword_case='upper', strip_comments=True)` | 13.4 KB | 57.12 ms | **0.92 ms** | **62.3x** |
| `parse()` — complex multi-CTE / window / JOIN analytics | 13.4 KB | 41.71 ms | **2.44 ms** | **17.1x** |

```text
split() — 270-statement migration script (50.2 KB)
sqlparse    ████████████████████████████████████████████  34.23 ms
rsqlparse   █                                              0.44 ms  (78.2x faster)

format(reindent=True, keyword_case='upper', strip_comments=True) (13.4 KB)
sqlparse    ████████████████████████████████████████████  57.12 ms
rsqlparse   █                                              0.92 ms  (62.3x faster)

parse() — complex multi-CTE analytics batch (13.4 KB)
sqlparse    ████████████████████████████████████████████  41.71 ms
rsqlparse   ███                                            2.44 ms  (17.1x faster)
```

### Peak Python Heap Memory (`tracemalloc`, lower is better)

| Workload | `sqlparse` Peak Py Heap | `rsqlparse` Peak Py Heap | Heap Reduction |
|---|---:|---:|---:|
| `format(reindent=True, keyword_case='upper', strip_comments=True)` | 1,128.4 KiB | **15.0 KiB** | **75.3x smaller** |
| `format(keyword_case='upper', strip_comments=True)` | 642.6 KiB | **14.4 KiB** | **44.6x smaller** |
| `split()` — 270-statement migration script | 394.5 KiB | **61.6 KiB** | **6.4x smaller** |
| `parse()` — full Python `sql.Statement` AST | 1,042.6 KiB | **1,016.7 KiB** | **1.0x** |

Because `split()` and `format()` execute lexing, statement splitting, grouping, and formatting **100% inside Rust**, Python allocates only the final `list[str]` or `str` — zero intermediate `Token` or `TokenList` objects.

---

## ReDoS & 2026 CVE Security Matrix

`rsqlparse` has **zero regular-expression engine dependencies** in its hot path. All lexing, delimited-span resolution, unquoted newline splitting, comment stripping, and grouping run in deterministic linear time with configurable depth (`MAX_GROUPING_DEPTH = 100`) and token (`MAX_GROUPING_TOKENS = 10000`) guards.

| Advisory / CVE | Attack Vector | `sqlparse 0.6.1` | `rsqlparse 0.1.0` | Speedup | Status |
|---|---|---:|---:|---:|---|
| **CVE-2026-59893** (`GHSA-prg7-hcfm-mfcr`) | 10,000 unclosed `$tag$` dollar quotes (`split`) | 71.51 ms | **0.62 ms** | **114.6x** | O(n) pre-indexed spans |
| **CVE-2026-59893** (`GHSA-prg7-hcfm-mfcr`) | 10,000 unclosed `/*` multiline comments (`split`) | 77.62 ms | **1.05 ms** | **74.0x** | O(n) pre-indexed spans |
| **CVE-2026-54284** | 1,000 deeply nested parentheses (`parse`) | 11.70 ms | **0.06 ms** | **208.2x** | Bounded depth -> `SQLParseError` |
| **CVE-2026-71491** (`GHSA-f2ff-p2ww-7p4p`) | 5,000 comment-only lines (`format(strip_comments=True)`) | 35.44 ms | **0.38 ms** | **92.7x** | Single-pass O(n) comment filter |
| **GHSA-3r5h-5jcg-gmgg** | 20,000 unclosed `'\` quotes (`format`) | 4.13 ms | **0.09 ms** | **43.5x** | O(n) unquoted newline scanner |
| **GHSA-cfqr-cjx5-5jcm** | 5,000-tuple `IN (...)` list (`format(reindent=True)`) | Bounded | **Bounded** | — | O(line) offset walk + token cap |
| **CVE-2026-59894** (`GHSA-3496-9g83-7v6x`) | Backslash breakout in `python`/`php` output | Escaped | **Escaped** | — | Backslash escaped before quotes |
| **CVE-2026-112307** (`GHSA-xmww-55xg-h3vc`) | `$var` / `${expr}` injection in `php` output | Escaped | **Escaped** | — | `$` escaped in PHP literals |

---

## Upstream Compatibility

Verified directly against [`andialbrecht/sqlparse`](https://github.com/andialbrecht/sqlparse) v0.6.1's complete pytest suite by aliasing `sqlparse` -> `rsqlparse` across all submodules:

| Upstream Test Suite | Result |
|---|---:|
| Full upstream suite (all 10 files: `test_cli`, `test_dos_prevention`, `test_format`, `test_grouping`, `test_keywords`, `test_parse`, `test_regressions`, `test_split`, `test_tokenize`, `test_utils`) | **537 / 537 passed (100%)** (+ 2 upstream `xfail`, 1 upstream `xpass` — identical to `sqlparse 0.6.1`, 4.1x faster wall time) |

All public modules and entry points are mirrored:
- `rsqlparse.split(sql, encoding=None, strip_semicolon=False)`
- `rsqlparse.format(sql, encoding=None, **options)`
- `rsqlparse.parse(sql, encoding=None)` & `rsqlparse.parsestream(stream, encoding=None)`
- `rsqlparse.tokens`, `rsqlparse.sql`, `rsqlparse.lexer`, `rsqlparse.keywords`, `rsqlparse.formatter`, `rsqlparse.filters`, `rsqlparse.engine`, `rsqlparse.exceptions`, `rsqlparse.utils`, `rsqlparse.cli`
- CLI entry point: `rsqlformat` (and `python -m rsqlparse`)
- Dynamic `Lexer` customization (`Lexer.get_default_instance().add_keywords(...)` / `set_SQL_REGEX(...)`) automatically falls back to custom rules and restores the Rust fast path on `default_initialization()`.

---

## Architecture

- [`src/tokens.rs`](https://github.com/brixtonpham/rsqlparse/blob/main/src/tokens.rs) — compact 1-byte `TokenKind` hierarchy mirroring `sqlparse.tokens`.
- [`src/keywords.rs`](https://github.com/brixtonpham/rsqlparse/blob/main/src/keywords.rs) — sorted static table of all 803 keywords across 9 SQL dialects (`COMMON`, `ORACLE`, `MYSQL`, `PLPGSQL`, `HQL`, `MSACCESS`, `SNOWFLAKE`, `BIGQUERY`, `KEYWORDS`) with zero heap allocation.
- [`src/lexer.rs`](https://github.com/brixtonpham/rsqlparse/blob/main/src/lexer.rs) — hand-written O(n) deterministic state-machine SQL lexer (no backtracking regexes, O(n) pre-indexed delimited spans).
- [`src/splitter.rs`](https://github.com/brixtonpham/rsqlparse/blob/main/src/splitter.rs) — stack-based O(n) `StatementSplitter` (`BEGIN`/`DECLARE`/`IF`/`CASE`/`FOR`/`WHILE`/`LOOP`/`END`, `GO`, parentheses).
- [`src/ast.rs`](https://github.com/brixtonpham/rsqlparse/blob/main/src/ast.rs) & [`src/grouping.rs`](https://github.com/brixtonpham/rsqlparse/blob/main/src/grouping.rs) — 25-pass SQL AST grouper with bounded depth and token caps.
- [`src/formatter.rs`](https://github.com/brixtonpham/rsqlparse/blob/main/src/formatter.rs) — full pure-Rust formatting pipeline (case folding, comment stripping, whitespace normalization, reindent, aligned indent, Python/PHP output escaping, O(n) unquoted newline splitting).
- [`src/lib.rs`](https://github.com/brixtonpham/rsqlparse/blob/main/src/lib.rs) — `#![forbid(unsafe_code)]`, Rust library API, and PyO3 (`abi3-py39`) `_core` extension.

---

## Development

```bash
# Run Rust fmt, clippy, unit tests, release maturin build, pytest, and attribution guard
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo clippy --lib --features extension-module -- -D warnings
cargo test
maturin develop --release
pytest
python benchmarks/bench.py
bash scripts/attribution-guard.sh files
```

---

## License

[BSD-3-Clause](https://github.com/brixtonpham/rsqlparse/blob/main/LICENSE)
