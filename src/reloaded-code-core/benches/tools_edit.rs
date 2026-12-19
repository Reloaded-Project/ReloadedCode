//! Benchmarks for `edit_file` on Rust source files.
//!
//! | Case               | Source   | Occurrences | replace_all |
//! | ------------------ | -------- | ----------- | ----------- |
//! | 1. rename_string   | corpus S | 1           | false       |
//! | 2. change_type     | corpus M | 1           | false       |
//! | 3. update_constant | corpus L | 1           | false       |
//! | 4. replace_all     | corpus L | 61          | true        |
//! | 5. not_found       | corpus M | 0           | false       |
//!
//! Quick run (1s measurement per benchmark):
//! ```sh
//! cargo bench -p reloaded-code-core --no-default-features --features blocking --bench tools_edit -- --sample-size 10 --measurement-time 1 --warm-up-time 1
//! ```

criterion_group!(benches, bench_edit_file);

criterion_main!(benches);

use common::{corpus_content, CorpusSize};
use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use reloaded_code_core::path::AbsolutePathResolver;
use reloaded_code_core::tools::{edit_file, EditError, EditRequest, EditSettings};
use tempfile::NamedTempFile;

mod common;

fn bench_edit_file(c: &mut Criterion) {
    let mut group = c.benchmark_group("edit_file");
    let settings = EditSettings::new();
    let small = corpus_content(CorpusSize::Small);
    let medium = corpus_content(CorpusSize::Medium);
    let large = corpus_content(CorpusSize::Large);

    for (name, content, old, new, expected_count) in [
        (
            "rename_string",
            small,
            r#""update_plan""#,
            r#""update_task_plan""#,
            1,
        ),
        (
            "change_type",
            medium,
            "mpsc::UnboundedSender<OutgoingMessage>,",
            "mpsc::Sender<OutgoingMessage>,",
            1,
        ),
        (
            "update_constant",
            large,
            "Duration::from_millis(100)",
            "Duration::from_millis(200)",
            1,
        ),
        ("replace_all", large, "process_id", "session_id", 61),
        (
            "not_found",
            medium,
            "__NONEXISTENT_STRING_XYZ_12345__",
            "replaced",
            0,
        ),
    ] {
        assert_eq!(content.matches(old).count(), expected_count, "{name}");
        group.bench_function(name, |b| {
            b.iter_batched(
                || {
                    let file = NamedTempFile::new().unwrap();
                    std::fs::write(file.path(), content).unwrap();
                    let request = EditRequest {
                        file_path: file.path().to_str().unwrap().to_owned(),
                        old_string: old.to_owned(),
                        new_string: new.to_owned(),
                        replace_all: expected_count > 1,
                    };
                    (file, request)
                },
                |(file, request)| {
                    let result = edit_file(&AbsolutePathResolver, request, &settings);
                    match expected_count {
                        0 => assert!(matches!(result, Err(EditError::NotFound))),
                        _ => assert!(result.is_ok(), "{name}: {result:?}"),
                    }

                    // Keep file cleanup outside the timed region.
                    (file, result)
                },
                BatchSize::PerIteration,
            )
        });
    }

    group.finish();
}
