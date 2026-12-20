//! Benchmarks for permission rule evaluation on the hot path.
//!
//! Measures [`Ruleset::evaluate`] and [`OptionRulesetExt::check`] on tool calls.
//! Cases cover exact matches, wildcards and both ends of the reverse scan.

criterion_group!(benches, bench_ruleset_evaluate, bench_check_permission);

criterion_main!(benches);

use core::hint::black_box;
use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use reloaded_code_core::permissions::{PermissionAction, Rule, Ruleset};
use reloaded_code_core::permissions_ext::OptionRulesetExt;

/// A single benchmark scenario for permission rule evaluation.
///
/// Each case pairs a tool name and subject path with a pre-built [`Ruleset`]
/// so that benches can iterate without constructing fixtures on every sample.
struct PermissionCase {
    name: &'static str,
    tool_name: &'static str,
    subject: &'static str,
    ruleset: Ruleset,
}

/// Benchmark [`OptionRulesetExt::check`] (ruleset lookup plus optional default
/// fallthrough) across all [`benchmark_cases`].
fn bench_check_permission(c: &mut Criterion) {
    let mut group = c.benchmark_group("permissions/check_permission");
    let cases = benchmark_cases();

    group.throughput(Throughput::Elements(1));

    for case in &cases {
        group.bench_with_input(BenchmarkId::new("ruleset", case.name), case, |b, case| {
            b.iter(|| {
                Some(black_box(&case.ruleset))
                    .check(black_box(case.tool_name), black_box(case.subject))
                    .expect("benchmark fixture should be allowed");
                black_box(())
            })
        });
    }

    group.finish();
}

/// Benchmark [`Ruleset::evaluate`] across all [`benchmark_cases`].
fn bench_ruleset_evaluate(c: &mut Criterion) {
    let mut group = c.benchmark_group("permissions/evaluate");
    let cases = benchmark_cases();

    group.throughput(Throughput::Elements(1));

    for case in &cases {
        group.bench_with_input(BenchmarkId::new("ruleset", case.name), case, |b, case| {
            b.iter(|| {
                black_box(
                    case.ruleset
                        .evaluate(black_box(case.tool_name), black_box(case.subject)),
                )
            })
        });
    }

    group.finish();
}

/// Builds exact and wildcard cases for rulesets of 1, 32 and 128 rules.
fn benchmark_cases() -> Vec<PermissionCase> {
    vec![
        PermissionCase {
            name: "exact_1_rule",
            tool_name: "read",
            subject: "/workspace/src/lib.rs",
            ruleset: build_ruleset(1, "read", "/workspace/src/lib.rs", false),
        },
        PermissionCase {
            name: "exact_last_of_32",
            tool_name: "read",
            subject: "/workspace/src/lib.rs",
            ruleset: build_ruleset(32, "read", "/workspace/src/lib.rs", false),
        },
        PermissionCase {
            name: "exact_first_of_128",
            tool_name: "read",
            subject: "/workspace/src/lib.rs",
            ruleset: build_ruleset(128, "read", "/workspace/src/lib.rs", true),
        },
        PermissionCase {
            name: "wildcard_subject_32_rules",
            tool_name: "read",
            subject: "/workspace/src/lib.rs",
            ruleset: build_ruleset(32, "read", "/workspace/src/*.rs", false),
        },
        PermissionCase {
            name: "wildcard_permission_32_rules",
            tool_name: "read",
            subject: "/workspace/src/lib.rs",
            ruleset: build_ruleset(32, "re?d", "/workspace/src/lib.rs", false),
        },
        PermissionCase {
            name: "wildcard_both_32_rules",
            tool_name: "read",
            subject: "/workspace/src/lib.rs",
            ruleset: build_ruleset(32, "r*d", "/workspace/src/*.rs", false),
        },
        PermissionCase {
            name: "wildcard_first_of_128",
            tool_name: "read",
            subject: "/workspace/src/lib.rs",
            ruleset: build_ruleset(128, "r*d", "/workspace/src/*.rs", true),
        },
    ]
}

/// Builds `rule_count - 1` deny rules and one allow rule, placed first for a full scan.
/// `rule_count` must be at least 1.
fn build_ruleset(rule_count: usize, tool: &str, pattern: &str, full_scan: bool) -> Ruleset {
    assert!(rule_count >= 1, "rule_count must be >= 1");
    let mut ruleset = Ruleset::with_capacity(rule_count);

    let winner = if full_scan { 0 } else { rule_count - 1 };
    for idx in 0..rule_count {
        if idx == winner {
            ruleset.push(Rule::new(tool, pattern, PermissionAction::Allow).unwrap());
            continue;
        }

        ruleset.push(
            Rule::new(
                format!("tool-{idx}"),
                format!("/workspace/other-{idx}.txt"),
                PermissionAction::Deny,
            )
            .expect("benchmark fixture patterns should not fail expansion"),
        );
    }

    ruleset
}
