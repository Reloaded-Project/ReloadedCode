//! Measures the cost of building an agent runtime and looking up delegation targets.
//!
//! Measures the cost of [`AgentRuntime::allowed_tools`],
//! [`AgentRuntime::summarize_callable_targets`], and
//! [`AgentRuntime::can_delegate_to`] across varying agent counts.
//!
//! Also measures standalone target queries, which skip runtime construction.

criterion_group!(benches, bench_runtime_task_caches, bench_callable_targets);

criterion_main!(benches);

use ahash::AHashMap;
use core::hint::black_box;
use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};
use indexmap::IndexMap;
use reloaded_code_agents::{
    callable_targets, AgentCatalog, AgentConfig, AgentMode, AgentRuntimeBuilder, AgentToolSettings,
    PermissionRule,
};
use reloaded_code_core::permissions::PermissionAction;
use reloaded_code_core::tool_metadata::{read as read_meta, task as task_meta};

/// Checks which agents a caller may delegate to, without building a runtime.
fn bench_callable_targets(c: &mut Criterion) {
    let mut group = c.benchmark_group("standalone/callable_targets");

    // Vary catalog size and Task permissions.
    for count in [16, 256, 1024] {
        for (name, permission) in [
            ("all", IndexMap::new()),
            ("some", patterned_task_permission()),
            (
                "none",
                IndexMap::from([(
                    task_meta::NAME.into(),
                    PermissionRule::Action(PermissionAction::Deny),
                )]),
            ),
        ] {
            // Build the catalog once, outside the timed loop.
            let catalog = build_catalog(count, permission);

            // Time the lookup against a prebuilt catalog.
            group.bench_function(BenchmarkId::new(name, count), |b| {
                b.iter(|| callable_targets(black_box(&catalog), "caller").unwrap())
            });
        }
    }

    group.finish();
}

/// Creates Task permissions: deny everything except matching review and worker names.
fn patterned_task_permission() -> IndexMap<String, PermissionRule> {
    let mut patterns = IndexMap::new();
    patterns.insert("*".to_string(), PermissionAction::Deny);
    patterns.insert("review-*".to_string(), PermissionAction::Allow);
    patterns.insert("worker-*".to_string(), PermissionAction::Allow);

    IndexMap::from([
        (task_meta::NAME.into(), PermissionRule::Pattern(patterns)),
        (
            read_meta::NAME.into(),
            PermissionRule::Action(PermissionAction::Allow),
        ),
    ])
}

fn build_catalog(agent_count: usize, permission: IndexMap<String, PermissionRule>) -> AgentCatalog {
    let mut agents = Vec::with_capacity(agent_count + 1);
    agents.push(build_agent("caller", AgentMode::Primary, permission));

    for idx in 0..agent_count {
        let name = match idx % 3 {
            0 => format!("review-{idx:03}"),
            1 => format!("worker-{idx:03}"),
            _ => format!("misc-{idx:03}"),
        };
        let mode = if idx % 11 == 0 {
            AgentMode::Primary
        } else {
            AgentMode::Subagent
        };
        agents.push(build_agent(&name, mode, IndexMap::new()));
    }

    AgentCatalog::from_entries(agents)
}

fn build_agent(
    name: &str,
    mode: AgentMode,
    permission: IndexMap<String, PermissionRule>,
) -> AgentConfig {
    AgentConfig {
        name: name.into(),
        mode,
        description: format!("{name} description").into(),
        model: None,
        hidden: false,
        temperature: None,
        top_p: None,
        permission,
        options: AHashMap::new(),
        tool_settings: AgentToolSettings::default(),
        prompt: Default::default(),
    }
}

/// Benchmark cached delegation queries against runtimes of 16, 64, and 256 agents.
///
/// The caller has explicit Task rules. The remaining agents use the default target list.
fn bench_runtime_task_caches(c: &mut Criterion) {
    let mut group = c.benchmark_group("runtime/task_caches");
    group.throughput(Throughput::Elements(1));

    for agent_count in [16_usize, 64, 256] {
        group.bench_function(BenchmarkId::new("build", agent_count), |b| {
            b.iter(|| build_runtime(black_box(agent_count)))
        });

        let runtime = build_runtime(agent_count);

        group.bench_with_input(
            BenchmarkId::new("allowed_tools", agent_count),
            &runtime,
            |b, runtime| b.iter(|| black_box(runtime.allowed_tools("caller"))),
        );

        group.bench_with_input(
            BenchmarkId::new("summaries", agent_count),
            &runtime,
            |b, runtime| b.iter(|| black_box(runtime.summarize_callable_targets("caller"))),
        );

        group.bench_with_input(
            BenchmarkId::new("can_delegate_hit", agent_count),
            &runtime,
            |b, runtime| b.iter(|| black_box(runtime.can_delegate_to("caller", "review-003"))),
        );

        group.bench_with_input(
            BenchmarkId::new("can_delegate_miss", agent_count),
            &runtime,
            |b, runtime| b.iter(|| black_box(runtime.can_delegate_to("caller", "misc-002"))),
        );
    }

    group.finish();
}
