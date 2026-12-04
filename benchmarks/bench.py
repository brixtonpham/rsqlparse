#!/usr/bin/env python3
"""Reproducible head-to-head benchmarks: upstream `sqlparse` vs compiled `rsqlparse`.

Every benchmark asserts exact output equality (or identical SQLParseError behavior)
before timing. Run via:

    .venv/bin/python benchmarks/bench.py
"""

import gc
import platform
import statistics
import sys
import time
import tracemalloc
from typing import Any, Callable, Dict, List, Tuple

import rsqlparse
import sqlparse


def build_migration_script(n_blocks: int = 25) -> str:
    """Build a ~50 KB multi-statement SQL migration script (150 statements)."""
    parts: List[str] = []
    for i in range(n_blocks):
        parts.append(
            f"""-- Migration block {i}: core tables and procedures
CREATE TABLE IF NOT EXISTS org_{i}.events (
    id BIGSERIAL PRIMARY KEY,
    tenant_id UUID NOT NULL,
    event_type VARCHAR(64) NOT NULL,
    payload JSONB NOT NULL DEFAULT '{{}}'::jsonb,
    created_at TIMESTAMP WITH TIME ZONE NOT NULL DEFAULT NOW()
);

CREATE INDEX idx_org_{i}_events_tenant ON org_{i}.events (tenant_id, created_at DESC);

INSERT INTO org_{i}.events (tenant_id, event_type, payload)
VALUES
    ('00000000-0000-0000-0000-{i:012d}', 'signup', '{{"plan": "pro", "seats": 5}}'),
    ('00000000-0000-0000-0001-{i:012d}', 'upgrade', '{{"plan": "enterprise", "seats": 50}}');

/* Trigger function with nested BEGIN...END and dollar-quoted body */
CREATE OR REPLACE FUNCTION org_{i}.audit_event() RETURNS trigger AS $$
BEGIN
    IF NEW.event_type = 'delete' THEN
        INSERT INTO audit_log (table_name, row_id) VALUES ('events', NEW.id);
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

UPDATE org_{i}.events SET event_type = 'verified' WHERE id > {i * 10} AND payload->>'plan' = 'pro';

DELETE FROM org_{i}.events WHERE created_at < DATE '2024-01-01';
"""
        )
    return "\n".join(parts)


ANALYTICS_QUERY = """
-- Quarterly revenue cohort rollup with window functions and nested CASE
WITH active_orgs AS (
    SELECT o.id, o.name, o.plan_tier, o.region,
           ROW_NUMBER() OVER (PARTITION BY o.region ORDER BY o.mrr DESC) AS rank_in_region
    FROM organizations o
    LEFT OUTER JOIN subscriptions s ON s.org_id = o.id AND s.status = 'active'
    WHERE o.deleted_at IS NULL
      AND o.created_at >= TIMESTAMP '2025-01-01 00:00:00'
      AND o.mrr BETWEEN 100.00 AND 500000.00
),
invoice_summary AS (
    SELECT i.org_id,
           COUNT(*) AS invoice_count,
           SUM(i.amount_cents) / 100.0 AS gross_revenue,
           SUM(CASE
               WHEN i.status = 'paid' THEN i.amount_cents
               WHEN i.status = 'partial' THEN i.paid_cents
               ELSE 0
           END) / 100.0 AS collected_revenue
    FROM invoices i
    INNER JOIN active_orgs ao ON ao.id = i.org_id
    WHERE i.issued_at >= DATE '2026-01-01'
      AND i.currency IN ('USD', 'EUR', 'GBP')
      AND i.memo NOT LIKE '%test%'
    GROUP BY i.org_id
    HAVING SUM(i.amount_cents) > 0
)
SELECT ao.region,
       ao.plan_tier,
       COUNT(DISTINCT ao.id) AS org_count,
       COALESCE(SUM(ins.gross_revenue), 0.0) AS total_gross,
       COALESCE(SUM(ins.collected_revenue), 0.0) AS total_collected,
       CASE
           WHEN SUM(ins.gross_revenue) > 1000000 THEN 'tier_a'
           WHEN SUM(ins.gross_revenue) > 250000 THEN 'tier_b'
           ELSE 'tier_c'
       END AS revenue_band
FROM active_orgs ao
LEFT JOIN invoice_summary ins ON ins.org_id = ao.id
WHERE ao.rank_in_region <= 100
GROUP BY ao.region, ao.plan_tier
ORDER BY total_collected DESC NULLS LAST, ao.region ASC
LIMIT 50;
"""

COMPLEX_ANALYTICS_BATCH = "\n".join([ANALYTICS_QUERY] * 8)


def time_fn(fn: Callable[[], Any], warmup: int = 3, repeats: int = 15) -> float:
    for _ in range(warmup):
        fn()
    samples: List[float] = []
    for _ in range(repeats):
        t0 = time.perf_counter()
        fn()
        samples.append((time.perf_counter() - t0) * 1000.0)
    return statistics.median(samples)


def measure_peak_kb(fn: Callable[[], Any]) -> float:
    gc.collect()
    tracemalloc.start()
    fn()
    _, peak = tracemalloc.get_traced_memory()
    tracemalloc.stop()
    return peak / 1024.0


def verify_ast_equal(s1: Any, s2: Any) -> None:
    assert str(s1) == str(s2)
    assert type(s1).__name__ == type(s2).__name__
    assert repr(s1.ttype) == repr(s2.ttype)
    assert s1.is_group == s2.is_group
    if s1.is_group:
        assert len(s1.tokens) == len(s2.tokens)
        for c1, c2 in zip(s1.tokens, s2.tokens):
            verify_ast_equal(c1, c2)


def main() -> None:
    migration_sql = build_migration_script(45)
    print(f"Python {platform.python_version()} | {platform.platform()}")
    print(f"sqlparse {sqlparse.__version__} vs rsqlparse {rsqlparse.__version__}")
    print(
        f"Migration payload: {len(migration_sql):,} bytes, "
        f"{len(rsqlparse.split(migration_sql))} statements"
    )
    print(f"Analytics batch:   {len(COMPLEX_ANALYTICS_BATCH):,} bytes")
    print()

    # 1. split() on 50 KB migration script
    ref_split = sqlparse.split(migration_sql)
    got_split = rsqlparse.split(migration_sql)
    assert ref_split == got_split, "split() mismatch!"

    # 2. format(reindent=True, keyword_case='upper', strip_comments=True)
    fmt_opts: Dict[str, Any] = {
        "reindent": True,
        "keyword_case": "upper",
        "strip_comments": True,
    }
    ref_fmt = sqlparse.format(COMPLEX_ANALYTICS_BATCH, **fmt_opts)
    got_fmt = rsqlparse.format(COMPLEX_ANALYTICS_BATCH, **fmt_opts)
    assert ref_fmt == got_fmt, "format(reindent) mismatch!"

    # 3. format(keyword_case='upper', strip_comments=True) (no reindent)
    fmt_light_opts: Dict[str, Any] = {
        "keyword_case": "upper",
        "strip_comments": True,
    }
    ref_fmt_light = sqlparse.format(COMPLEX_ANALYTICS_BATCH, **fmt_light_opts)
    got_fmt_light = rsqlparse.format(COMPLEX_ANALYTICS_BATCH, **fmt_light_opts)
    assert ref_fmt_light == got_fmt_light, "format(light) mismatch!"

    # 4. parse() on complex analytics SQL
    ref_parse = sqlparse.parse(COMPLEX_ANALYTICS_BATCH)
    got_parse = rsqlparse.parse(COMPLEX_ANALYTICS_BATCH)
    assert len(ref_parse) == len(got_parse)
    for a, b in zip(ref_parse, got_parse):
        verify_ast_equal(a, b)

    benchmarks: List[Tuple[str, Callable[[], Any], Callable[[], Any]]] = [
        (
            "split() — 270-stmt migration (~50 KB)",
            lambda: sqlparse.split(migration_sql),
            lambda: rsqlparse.split(migration_sql),
        ),
        (
            "format(reindent+upper+strip_comments) (~12 KB)",
            lambda: sqlparse.format(COMPLEX_ANALYTICS_BATCH, **fmt_opts),
            lambda: rsqlparse.format(COMPLEX_ANALYTICS_BATCH, **fmt_opts),
        ),
        (
            "format(upper+strip_comments) (~12 KB)",
            lambda: sqlparse.format(COMPLEX_ANALYTICS_BATCH, **fmt_light_opts),
            lambda: rsqlparse.format(COMPLEX_ANALYTICS_BATCH, **fmt_light_opts),
        ),
        (
            "parse() — complex multi-CTE analytics (~12 KB)",
            lambda: sqlparse.parse(COMPLEX_ANALYTICS_BATCH),
            lambda: rsqlparse.parse(COMPLEX_ANALYTICS_BATCH),
        ),
    ]

    print("=== Throughput & Latency (median ms) ===")
    print(f"{'Workload':<48} | {'sqlparse':>10} | {'rsqlparse':>10} | {'Speedup':>8}")
    print("-" * 86)
    for name, fn_py, fn_rs in benchmarks:
        t_py = time_fn(fn_py, warmup=2, repeats=11)
        t_rs = time_fn(fn_rs, warmup=3, repeats=21)
        speedup = t_py / t_rs if t_rs > 0 else float("inf")
        print(f"{name:<48} | {t_py:8.2f}ms | {t_rs:8.2f}ms | {speedup:7.1f}x")

    print()
    print("=== Adversarial / 2026 CVE Payloads (median ms) ===")
    adv_cases: List[Tuple[str, Callable[[], Any], Callable[[], Any]]] = []

    p_dollar = "$tag$" * 10_000
    assert list(sqlparse.lexer.tokenize(p_dollar)) == list(
        rsqlparse.lexer.tokenize(p_dollar)
    )
    adv_cases.append(
        (
            "CVE-2026-59893: 10k unclosed $tag$ (split)",
            lambda: sqlparse.split(p_dollar),
            lambda: rsqlparse.split(p_dollar),
        )
    )

    p_comment = "/* " * 10_000
    assert sqlparse.split(p_comment) == rsqlparse.split(p_comment)
    adv_cases.append(
        (
            "CVE-2026-59893: 10k unclosed /* (split)",
            lambda: sqlparse.split(p_comment),
            lambda: rsqlparse.split(p_comment),
        )
    )

    p_quotes = "'\\" * 20_000
    assert sqlparse.format(p_quotes) == rsqlparse.format(p_quotes)
    adv_cases.append(
        (
            "GHSA-3r5h-5jcg-gmgg: 20k unclosed '\\ (format)",
            lambda: sqlparse.format(p_quotes),
            lambda: rsqlparse.format(p_quotes),
        )
    )

    p_comments_only = "-- comment line\n" * 5_000
    assert sqlparse.format(p_comments_only, strip_comments=True) == rsqlparse.format(
        p_comments_only, strip_comments=True
    )
    adv_cases.append(
        (
            "CVE-2026-71491: 5k comment-only lines (format)",
            lambda: sqlparse.format(p_comments_only, strip_comments=True),
            lambda: rsqlparse.format(p_comments_only, strip_comments=True),
        )
    )

    p_parens = "SELECT " + "(" * 1000 + "1" + ")" * 1000

    def _expect_err(fn: Callable[[], Any], exc_cls: type) -> None:
        try:
            fn()
        except exc_cls:
            return
        raise AssertionError("Expected SQLParseError")

    _expect_err(lambda: sqlparse.parse(p_parens), sqlparse.exceptions.SQLParseError)
    _expect_err(lambda: rsqlparse.parse(p_parens), rsqlparse.exceptions.SQLParseError)
    adv_cases.append(
        (
            "CVE-2026-54284: 1000 nested parens (parse)",
            lambda: _expect_err(
                lambda: sqlparse.parse(p_parens), sqlparse.exceptions.SQLParseError
            ),
            lambda: _expect_err(
                lambda: rsqlparse.parse(p_parens), rsqlparse.exceptions.SQLParseError
            ),
        )
    )

    print(f"{'Adversarial Workload':<48} | {'sqlparse':>10} | {'rsqlparse':>10} | {'Speedup':>8}")
    print("-" * 86)
    for name, fn_py, fn_rs in adv_cases:
        t_py = time_fn(fn_py, warmup=1, repeats=7)
        t_rs = time_fn(fn_rs, warmup=2, repeats=15)
        speedup = t_py / t_rs if t_rs > 0 else float("inf")
        print(f"{name:<48} | {t_py:8.2f}ms | {t_rs:8.2f}ms | {speedup:7.1f}x")

    print()
    print("=== Peak Python Heap Memory (tracemalloc, KiB) ===")
    print(f"{'Workload':<48} | {'sqlparse':>10} | {'rsqlparse':>10} | {'Reduction':>9}")
    print("-" * 87)
    for name, fn_py, fn_rs in benchmarks:
        m_py = measure_peak_kb(fn_py)
        m_rs = measure_peak_kb(fn_rs)
        ratio = m_py / m_rs if m_rs > 0 else float("inf")
        print(f"{name:<48} | {m_py:7.1f}KiB | {m_rs:7.1f}KiB | {ratio:8.1f}x")


if __name__ == "__main__":
    sys.exit(main() or 0)
