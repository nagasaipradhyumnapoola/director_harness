//! Phase 5 measurements (spec §122): does the selector pick the simplest
//! sufficient profile on fixed tasks, and what does `direct`'s minimum
//! context save against the full compiled context?
//!
//! Run with `--nocapture` to see the tables.

use director_contracts::{GoalContract, MemoryCategory};
use director_core::{
    context::{self, TaskContext},
    memory::{MemoryStore, NewMemory},
    profile::{ModelTier, Profile, Signals, select},
};

/// (objective, runnable checks, protected paths, tier, expected profile)
const CASES: &[(&str, usize, usize, ModelTier, Profile)] = &[
    (
        "Rename `fmt_row` to `format_row` in src/table.py",
        1,
        0,
        ModelTier::Strong,
        Profile::Direct,
    ),
    (
        "Fix the typo in the README heading",
        1,
        0,
        ModelTier::Strong,
        Profile::Direct,
    ),
    (
        "Bump the version in Cargo.toml to 0.2.0",
        1,
        0,
        ModelTier::Strong,
        Profile::Direct,
    ),
    (
        "Rename the helper `fmt_row` to `format_row`",
        1,
        0,
        ModelTier::Light,
        Profile::Standard,
    ),
    (
        "Rename the helper `fmt_row` to `format_row`",
        0,
        0,
        ModelTier::Strong,
        Profile::Standard,
    ),
    (
        "Rename the helper `fmt_row` to `format_row`",
        1,
        3,
        ModelTier::Strong,
        Profile::Standard,
    ),
    (
        "Add a CSV export command to the CLI that writes the report rows with a header line, \
         honours the --delimiter flag, quotes fields that contain the delimiter and documents \
         the new command in the usage text",
        2,
        0,
        ModelTier::Strong,
        Profile::Standard,
    ),
    (
        "The importer crashes on files with a BOM",
        1,
        0,
        ModelTier::Strong,
        Profile::Diagnostic,
    ),
    (
        "test_parse_dates fails since the last release",
        1,
        0,
        ModelTier::Strong,
        Profile::Diagnostic,
    ),
    (
        "Pagination returns the wrong page after a filter",
        1,
        0,
        ModelTier::Strong,
        Profile::Diagnostic,
    ),
    (
        "Fix the flaky retry test in the scheduler",
        1,
        0,
        ModelTier::Strong,
        Profile::Diagnostic,
    ),
    (
        "Add rate limiting to the login endpoint",
        1,
        0,
        ModelTier::Strong,
        Profile::HighAssurance,
    ),
    (
        "Rotate the API credentials loader to read from the vault",
        1,
        0,
        ModelTier::Strong,
        Profile::HighAssurance,
    ),
    (
        "Write the data migration for the new billing table",
        1,
        0,
        ModelTier::Strong,
        Profile::HighAssurance,
    ),
    // Sensitive outranks a failure: the cost of a wrong fix is the higher one.
    (
        "The password reset email crashes for unicode names",
        1,
        0,
        ModelTier::Strong,
        Profile::HighAssurance,
    ),
    // Whole words only: these mention no sensitive or failing thing.
    (
        "Document the `authority` and `tokenizer` fields",
        1,
        0,
        ModelTier::Strong,
        Profile::Direct,
    ),
];

#[test]
fn the_selector_picks_the_simplest_sufficient_profile_on_fixed_tasks() {
    let mut report = String::new();
    let mut right = 0;
    for &(objective, checks, protected, tier, want) in CASES {
        let s = select(&Signals {
            objective,
            criteria: checks,
            checks,
            protected,
            open_failures: 0,
            tier,
        });
        let ok = s.profile == want;
        right += usize::from(ok);
        report.push_str(&format!(
            "{} {:<15} {:<10} {}\n    {}\n",
            if ok { "ok  " } else { "MISS" },
            s.profile.as_str(),
            s.category,
            objective.chars().take(70).collect::<String>(),
            s.reasons.join("; ")
        ));
    }
    println!("{report}selector agreement: {right}/{}", CASES.len());
    assert_eq!(right, CASES.len(), "\n{report}");
}

#[tokio::test]
async fn direct_compiles_a_fraction_of_the_full_context_and_keeps_the_rules() {
    let dir = tempfile::tempdir().expect("tmp");
    let memory = MemoryStore::in_memory().await.expect("memory");
    let rules = [
        "Never commit files under secrets/.",
        "Run the formatter before finishing.",
    ];
    for r in rules {
        let mut m = NewMemory::from_user(MemoryCategory::CodingStandard, r);
        m.pinned = true;
        memory.add(m).await.expect("add");
    }
    for i in 0..30 {
        memory
            .add(NewMemory::from_user(
                MemoryCategory::Architecture,
                format!("The table module {i} renders rows with fmt_row and keeps fixtures in tests/table_{i}/."),
            ))
            .await
            .expect("add");
    }
    let full = TaskContext {
        memory: Some(memory),
        ..TaskContext::default()
    };
    let goal =
        GoalContract::from_objective("Rename fmt_row to format_row in the table module", vec![]);
    let all = context::compile(&goal, &full, dir.path(), true).await;
    let min = context::compile(&goal, &full.pinned_only(), dir.path(), true).await;
    let (t_all, t_min) = (context::tokens(&all.text), context::tokens(&min.text));
    println!(
        "first message: standard {t_all} tokens, direct {t_min} tokens ({:.0}%)",
        100.0 * t_min as f64 / t_all as f64
    );
    for r in rules {
        assert!(min.text.contains(r), "direct dropped a pinned rule: {r}");
    }
    assert!(
        !min.text.contains("fixtures in tests/table_"),
        "searched memory in direct"
    );
    assert!(t_min * 2 < t_all, "direct {t_min} vs standard {t_all}");
}
