//! Diagnosis (spec §23–25): from failed checks to a Failure Record that
//! keeps the observed symptoms apart from the suspected cause.
//!
//! Each failing check is a symptom. The suspected origin is where the
//! failures arise in the project's own code: the innermost project frame of
//! each trace, outside the tests, ranked by how many failing checks pass
//! through it. A bug in a shared helper surfaces in every caller's test,
//! but every trace ends in the helper.
//!
//! Confidence comes only from evidence: one trace pointing somewhere is
//! probable; several independent checks converging on the same place, or
//! a regression in a file this run changed, reproduced, is strongly
//! supported. Confirmed is reserved for a fix at the origin that made the
//! checks pass (see [`resolve`]).

use std::collections::{BTreeMap, BTreeSet};

use director_contracts::{
    AcceptanceCriterion, Attribution, Confidence, CriterionId, EvidenceRecord, FailureId,
    FailureRecord, FailureResolution, Hypothesis, Location, SCHEMA_VERSION, StackFrame, TaskId,
    TraceFailure, WorkspaceVersion,
};

use crate::trace;

/// One failed check, as the diagnosis sees it.
#[derive(Debug, Clone, Copy)]
pub struct FailedCheck<'a> {
    pub criterion: &'a AcceptanceCriterion,
    /// Its latest (failing) evidence.
    pub evidence: &'a EvidenceRecord,
    /// It passed before any work: the run broke it.
    pub regression: bool,
}

/// What else is known when diagnosing.
#[derive(Debug, Clone, Default)]
pub struct Context {
    /// Files changed since the run started.
    pub changed: Vec<String>,
    /// Whether the failing checks failed the same way when run again;
    /// `None` when they were not run again.
    pub reproduced: Option<bool>,
    /// Project files and directories at the workspace root, to tell a
    /// missing dependency from a broken project import.
    pub top_level: BTreeSet<String>,
}

/// Exit codes shells use for "command not found".
const NOT_FOUND_CODES: &[&str] = &["127", "9009"];

/// Diagnoses one round of failed checks. `None` when nothing failed.
pub fn diagnose(
    task_id: TaskId,
    round: u32,
    version: WorkspaceVersion,
    failed: &[FailedCheck<'_>],
    ctx: &Context,
) -> Option<FailureRecord> {
    if failed.is_empty() {
        return None;
    }
    // Every failure, tagged with the check it came from. A check whose
    // output had no recognisable trace still contributes its error line.
    let mut failures: Vec<(usize, TraceFailure)> = Vec::new();
    for (i, f) in failed.iter().enumerate() {
        if f.evidence.traces.is_empty() {
            failures.push((i, untraced(&f.evidence.observed_result)));
        } else {
            failures.extend(f.evidence.traces.iter().cloned().map(|t| (i, t)));
        }
    }

    let mut hypotheses = Vec::new();
    if ctx.reproduced == Some(false) {
        hypotheses.push(Hypothesis {
            statement: "The failure did not repeat when the checks ran again: the check is \
                        flaky, or depends on timing, order or the environment."
                .into(),
            location: None,
            attribution: Attribution::VerificationFailure,
            confidence: Confidence::Probable,
            support: vec![
                "the same checks, run again on unchanged files, gave a different result".into(),
            ],
        });
    }
    hypotheses.extend(environment(failed, &failures, ctx));
    if let Some(h) = origin(failed, &failures, ctx) {
        hypotheses.push(h);
    }
    if hypotheses.is_empty() {
        hypotheses.push(unlocated(failed, ctx));
    }
    // A flaky result undermines every code hypothesis built on it.
    if ctx.reproduced == Some(false) {
        for h in hypotheses.iter_mut().skip(1) {
            h.confidence = Confidence::Unresolved;
        }
    }
    hypotheses.sort_by_key(|h| std::cmp::Reverse(h.confidence));

    let mut signatures: Vec<String> = failures.iter().map(|(_, f)| trace::signature(f)).collect();
    signatures.sort_unstable();
    signatures.dedup();

    Some(FailureRecord {
        schema_version: SCHEMA_VERSION,
        id: FailureId::new(),
        task_id,
        round,
        workspace_version: version,
        criterion_ids: failed.iter().map(|f| f.criterion.id).collect(),
        evidence_ids: failed.iter().map(|f| f.evidence.id).collect(),
        symptom: symptom(failed, &failures),
        reproduced: ctx.reproduced,
        hypotheses,
        signature: signatures.join("\n"),
    })
}

/// Closes a record once the failing checks pass. `correction` is what
/// changed between the diagnosis and the passing checks.
pub fn resolve(
    record: &FailureRecord,
    correction: Vec<String>,
    verified: bool,
) -> FailureResolution {
    let lead = record
        .hypotheses
        .iter()
        .find(|h| h.location.is_some() && h.attribution == Attribution::ImplementationDefect);
    let origin = lead
        .and_then(|h| h.location.as_ref())
        .map(|l| l.path.clone());
    let touched_origin = origin.as_ref().is_some_and(|o| correction.contains(o));
    // A fix at the suspected origin that made the checks pass confirms it.
    // A fix elsewhere leaves the hypothesis where it was: the cause may have
    // been worked around rather than found.
    let confidence = match (verified, touched_origin, lead) {
        (true, true, Some(_)) => Confidence::Confirmed,
        (_, _, Some(h)) => h.confidence,
        _ => Confidence::Unresolved,
    };
    let lesson = match (&origin, verified, touched_origin) {
        (Some(o), true, true) => format!(
            "{}: the cause was in {o}; fixing it there made the checks pass",
            first_line(&record.symptom)
        ),
        (Some(o), true, false) => format!(
            "{}: fixed in {} rather than at the suspected origin {o}",
            first_line(&record.symptom),
            if correction.is_empty() {
                "no file".to_owned()
            } else {
                correction.join(", ")
            }
        ),
        (_, true, _) => format!(
            "{}: fixed by changing {}",
            first_line(&record.symptom),
            correction.join(", ")
        ),
        (_, false, _) => format!("{}: still failing", first_line(&record.symptom)),
    };
    FailureResolution {
        failure_id: record.id,
        correction_paths: correction,
        touched_origin,
        verified,
        confidence,
        lesson,
    }
}

/// Whether `path` is a test file: the check, not the code it checks.
pub fn is_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    lower
        .split('/')
        .any(|d| matches!(d, "tests" | "test" | "__tests__" | "spec" | "testing"))
        || name.starts_with("test_")
        || name == "conftest.py"
        || [
            "_test.py",
            "_test.go",
            "_test.rs",
            ".test.js",
            ".test.ts",
            ".spec.js",
            ".spec.ts",
            ".test.tsx",
            ".spec.tsx",
            "test.java",
            "tests.rs",
        ]
        .iter()
        .any(|s| name.ends_with(s))
}

/// The best place for a cause, if the traces point at one.
fn origin(
    failed: &[FailedCheck<'_>],
    failures: &[(usize, TraceFailure)],
    ctx: &Context,
) -> Option<Hypothesis> {
    #[derive(Default)]
    struct Candidate {
        checks: BTreeSet<usize>,
        frame: Option<StackFrame>,
        /// Project frames that called into it: where the symptoms showed.
        callers: BTreeSet<String>,
        errors: BTreeSet<String>,
    }
    let mut candidates: BTreeMap<(String, String), Candidate> = BTreeMap::new();
    for (check, f) in failures {
        let Some(at) = f
            .frames
            .iter()
            .rposition(|fr| fr.in_project && !is_test_path(&fr.path))
        else {
            continue;
        };
        let frame = &f.frames[at];
        let key = (
            frame.path.clone(),
            frame.function.clone().unwrap_or_default(),
        );
        let c = candidates.entry(key).or_default();
        c.checks.insert(*check);
        c.frame.get_or_insert_with(|| frame.clone());
        if let Some(t) = &f.error_type {
            c.errors.insert(t.clone());
        }
        for caller in f.frames[..at].iter().rev().filter(|fr| fr.in_project) {
            if caller.path != frame.path || caller.function != frame.function {
                c.callers.insert(describe(caller));
                break;
            }
        }
    }
    let changed = |p: &str| ctx.changed.iter().any(|c| c == p);
    let regressed = |checks: &BTreeSet<usize>| checks.iter().any(|i| failed[*i].regression);
    let (_, best) = candidates.into_iter().max_by_key(|(_, c)| {
        let path = c.frame.as_ref().map_or("", |f| f.path.as_str());
        (
            c.checks.len(),
            changed(path) && regressed(&c.checks),
            changed(path),
            std::cmp::Reverse(path.to_owned()),
        )
    })?;
    let frame = best.frame?;
    let n = best.checks.len();
    let total = failed.len();

    let mut support = vec![format!(
        "{n} of {total} failing check{} fail{} inside {}",
        if total == 1 { "" } else { "s" },
        if n == 1 { "s" } else { "" },
        describe(&frame)
    )];
    if !best.callers.is_empty() {
        support.push(format!(
            "reached from {}: where the failure shows, not where it starts",
            best.callers.iter().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    let file_changed = changed(&frame.path);
    let regression = regressed(&best.checks);
    if file_changed && regression {
        support.push(format!(
            "{} changed in this run, and the check passed before the work",
            frame.path
        ));
    } else if file_changed {
        support.push(format!("{} changed in this run", frame.path));
    }
    match ctx.reproduced {
        Some(true) => support.push("the failure repeated when the checks ran again".into()),
        None => support.push("not run again to confirm it repeats".into()),
        Some(false) => {}
    }

    let converging = n >= 2;
    let confidence = if ctx.reproduced == Some(true) && (converging || (file_changed && regression))
    {
        Confidence::StronglySupported
    } else {
        Confidence::Probable
    };
    let errors = best.errors.into_iter().collect::<Vec<_>>().join(", ");
    let statement = if converging {
        format!(
            "The failures share one origin: {}. Every failing check reaches it, so the defect \
             is there, in code they all use, rather than in each caller.",
            describe(&frame)
        )
    } else {
        format!("The failure starts in {}.", describe(&frame))
    };
    Some(Hypothesis {
        statement: if errors.is_empty() {
            statement
        } else {
            format!("{statement} It raises {errors}.")
        },
        location: Some(Location {
            path: frame.path.clone(),
            line: (frame.line > 0).then_some(frame.line),
            function: frame.function.clone(),
        }),
        attribution: Attribution::ImplementationDefect,
        confidence,
        support,
    })
}

/// Causes outside the project's code: a missing command, a missing
/// dependency, a timeout.
fn environment(
    failed: &[FailedCheck<'_>],
    failures: &[(usize, TraceFailure)],
    ctx: &Context,
) -> Vec<Hypothesis> {
    let mut out = Vec::new();
    for f in failed {
        let observed = &f.evidence.observed_result;
        let code = observed
            .strip_prefix("exit code: ")
            .and_then(|r| r.lines().next())
            .unwrap_or("");
        let low = observed.to_lowercase();
        if NOT_FOUND_CODES.contains(&code)
            || low.contains("command not found")
            || low.contains("is not recognized as an internal or external command")
        {
            out.push(Hypothesis {
                statement: format!(
                    "The check `{}` could not start a program it needs: it is not installed or \
                     not on PATH.",
                    f.evidence.procedure
                ),
                location: None,
                attribution: Attribution::EnvironmentFailure,
                confidence: Confidence::StronglySupported,
                support: vec![format!(
                    "exit code {code}, the shell's \"command not found\""
                )],
            });
        } else if observed.starts_with("timed out after") {
            out.push(Hypothesis {
                statement: format!(
                    "The check `{}` did not finish in time: the code may loop or wait forever, \
                     or the machine is too slow for the timeout.",
                    f.evidence.procedure
                ),
                location: None,
                attribution: Attribution::Unknown,
                confidence: Confidence::Unresolved,
                support: vec![observed.clone()],
            });
        }
    }
    let mut missing = BTreeSet::new();
    for (_, f) in failures {
        let Some(module) = missing_module(f) else {
            continue;
        };
        let top = module.split('.').next().unwrap_or(&module).to_owned();
        let in_project =
            ctx.top_level.contains(&top) || ctx.top_level.contains(&format!("{top}.py"));
        if !in_project && missing.insert(top.clone()) {
            out.push(Hypothesis {
                statement: format!(
                    "The dependency `{top}` is not installed: nothing in the project provides it."
                ),
                location: None,
                attribution: Attribution::DependencyFailure,
                confidence: Confidence::Probable,
                support: vec![f.symptom.clone()],
            });
        }
    }
    out
}

/// No trace located the failure: the best that can be said, with what
/// this run changed as the suspects.
fn unlocated(failed: &[FailedCheck<'_>], ctx: &Context) -> Hypothesis {
    let suspects: Vec<&String> = ctx.changed.iter().filter(|p| !is_test_path(p)).collect();
    let regression = failed.iter().any(|f| f.regression);
    let (statement, confidence) = match (suspects.as_slice(), regression) {
        ([], _) => (
            "The output does not show where the failure starts.".to_owned(),
            Confidence::Unresolved,
        ),
        (s, true) => (
            format!(
                "A check that passed before the work now fails; the cause is likely in what \
                 this run changed: {}.",
                s.iter().map(|p| p.as_str()).collect::<Vec<_>>().join(", ")
            ),
            Confidence::Probable,
        ),
        (s, false) => (
            format!(
                "The output does not show where the failure starts; files changed in this \
                 run: {}.",
                s.iter().map(|p| p.as_str()).collect::<Vec<_>>().join(", ")
            ),
            Confidence::Unresolved,
        ),
    };
    let first = failed[0];
    Hypothesis {
        statement,
        location: None,
        attribution: Attribution::Unknown,
        confidence,
        support: vec![format!(
            "`{}`: {}",
            first.evidence.procedure,
            first_line(&untraced(&first.evidence.observed_result).symptom)
        )],
    }
}

/// The symptom: the distinct error lines and how many checks show each.
fn symptom(failed: &[FailedCheck<'_>], failures: &[(usize, TraceFailure)]) -> String {
    let mut by_text: BTreeMap<&str, BTreeSet<usize>> = BTreeMap::new();
    for (i, f) in failures {
        by_text.entry(f.symptom.as_str()).or_default().insert(*i);
    }
    let mut lines: Vec<(usize, &str)> = by_text.into_iter().map(|(t, c)| (c.len(), t)).collect();
    lines.sort_by_key(|l| std::cmp::Reverse(l.0));
    let total = failed.len();
    let mut out: Vec<String> = lines
        .iter()
        .take(3)
        .map(|(n, t)| {
            if total > 1 {
                format!("{t} ({n} of {total} checks)")
            } else {
                (*t).to_owned()
            }
        })
        .collect();
    if lines.len() > 3 {
        out.push(format!("and {} other errors", lines.len() - 3));
    }
    out.join("\n")
}

/// A pseudo-failure for output with no trace: its last error-like line.
fn untraced(observed: &str) -> TraceFailure {
    let body = observed
        .strip_prefix("exit code: ")
        .and_then(|r| r.split_once('\n').map(|(_, b)| b))
        .unwrap_or(observed);
    let line = body
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| {
            let low = l.to_lowercase();
            low.contains("error") || low.contains("fail") || low.contains("assert")
        })
        .or_else(|| body.lines().rev().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or(observed.lines().next().unwrap_or(""));
    TraceFailure {
        symptom: line.to_owned(),
        error_type: None,
        frames: Vec::new(),
    }
}

fn missing_module(f: &TraceFailure) -> Option<String> {
    if !matches!(
        f.error_type.as_deref(),
        Some("ModuleNotFoundError" | "ImportError")
    ) {
        return None;
    }
    let (_, rest) = f.symptom.split_once("No module named ")?;
    Some(rest.trim().trim_matches(['\'', '"']).to_owned())
}

fn describe(f: &StackFrame) -> String {
    match &f.function {
        Some(func) => format!("`{func}` in {}:{}", f.path, f.line),
        None => format!("{}:{}", f.path, f.line),
    }
}

/// The first line, without a trailing "(n of m checks)" count.
fn first_line(s: &str) -> &str {
    let line = s.lines().next().unwrap_or("");
    match line.rfind(" (") {
        Some(i) if line.ends_with(" checks)") => &line[..i],
        _ => line,
    }
}

/// The criteria whose latest evidence failed, with their evidence.
pub fn failed_checks<'a>(
    criteria: &'a [AcceptanceCriterion],
    evidence: &'a [EvidenceRecord],
) -> Vec<FailedCheck<'a>> {
    use director_contracts::CriterionStatus;
    criteria
        .iter()
        .filter(|c| c.check_command.is_some() && c.status == CriterionStatus::Failed)
        .filter_map(|c| {
            let ev = evidence
                .iter()
                .rev()
                .find(|e| e.criterion_id == c.id && !e.baseline)?;
            Some(FailedCheck {
                criterion: c,
                evidence: ev,
                regression: crate::gate::baseline_status(c, evidence)
                    == Some(CriterionStatus::Passed),
            })
        })
        .collect()
}

/// The criteria a record covers.
pub fn covers(record: &FailureRecord, id: CriterionId) -> bool {
    record.criterion_ids.contains(&id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use director_contracts::{CriterionStatus, EvidenceId, VerificationMethod};

    fn frame(path: &str, line: u32, func: &str) -> StackFrame {
        StackFrame {
            path: path.into(),
            line,
            function: Some(func.into()),
            in_project: true,
        }
    }

    fn evidence(
        c: &AcceptanceCriterion,
        observed: &str,
        traces: Vec<TraceFailure>,
    ) -> EvidenceRecord {
        EvidenceRecord {
            schema_version: 1,
            id: EvidenceId::new(),
            task_id: TaskId::new(),
            criterion_id: c.id,
            evaluated_version: WorkspaceVersion(1),
            method: VerificationMethod::Deterministic,
            executed_at: Utc::now(),
            procedure: c.check_command.clone().unwrap_or_default(),
            observed_result: observed.into(),
            status: CriterionStatus::Failed,
            limitations: vec![],
            content_digest: None,
            evaluator_digest: None,
            environment: None,
            baseline: false,
            traces,
        }
    }

    fn type_error(test: &str, caller: &str) -> TraceFailure {
        TraceFailure {
            symptom: "TypeError: can only concatenate str (not \"int\") to str".into(),
            error_type: Some("TypeError".into()),
            frames: vec![
                frame(&format!("tests/test_{test}.py"), 5, &format!("test_{test}")),
                frame(&format!("app/{caller}.py"), 9, caller),
                frame("app/util.py", 3, "pad"),
            ],
        }
    }

    #[test]
    fn a_shared_origin_is_told_apart_from_its_callers() {
        let cs: Vec<AcceptanceCriterion> = ["report", "invoice", "label"]
            .iter()
            .map(|n| AcceptanceCriterion::deterministic(*n, format!("pytest tests/test_{n}.py")))
            .collect();
        let evs: Vec<EvidenceRecord> = cs
            .iter()
            .zip(["report", "invoice", "label"])
            .map(|(c, n)| evidence(c, "exit code: 1\n...", vec![type_error(n, n)]))
            .collect();
        let failed: Vec<FailedCheck> = cs
            .iter()
            .zip(&evs)
            .map(|(c, e)| FailedCheck {
                criterion: c,
                evidence: e,
                regression: false,
            })
            .collect();
        let ctx = Context {
            reproduced: Some(true),
            ..Context::default()
        };
        let r = diagnose(TaskId::new(), 1, WorkspaceVersion(1), &failed, &ctx).expect("record");

        let lead = &r.hypotheses[0];
        let at = lead.location.as_ref().expect("located");
        assert_eq!(
            (at.path.as_str(), at.function.as_deref()),
            ("app/util.py", Some("pad"))
        );
        assert_eq!(lead.attribution, Attribution::ImplementationDefect);
        assert_eq!(lead.confidence, Confidence::StronglySupported);
        assert!(
            lead.support[0].starts_with("3 of 3 failing checks"),
            "{:?}",
            lead.support
        );
        assert!(
            lead.support[1].contains("app/report.py"),
            "callers are named as symptoms"
        );
        assert!(r.symptom.contains("(3 of 3 checks)"));
        assert_eq!(r.reproduced, Some(true));

        // Unconfirmed until it repeats; a single check only probable.
        let once = diagnose(
            TaskId::new(),
            1,
            WorkspaceVersion(1),
            &failed[..1],
            &Context::default(),
        )
        .expect("record");
        assert_eq!(once.hypotheses[0].confidence, Confidence::Probable);
    }

    #[test]
    fn a_failure_that_does_not_repeat_points_at_the_check() {
        let c = AcceptanceCriterion::deterministic("t", "pytest");
        let e = evidence(&c, "exit code: 1", vec![type_error("report", "report")]);
        let failed = [FailedCheck {
            criterion: &c,
            evidence: &e,
            regression: false,
        }];
        let ctx = Context {
            reproduced: Some(false),
            ..Context::default()
        };
        let r = diagnose(TaskId::new(), 1, WorkspaceVersion(1), &failed, &ctx).expect("record");
        assert_eq!(
            r.hypotheses[0].attribution,
            Attribution::VerificationFailure
        );
        assert!(
            r.hypotheses
                .iter()
                .skip(1)
                .all(|h| h.confidence == Confidence::Unresolved)
        );
    }

    #[test]
    fn environment_and_dependency_failures_are_not_blamed_on_the_code() {
        let c = AcceptanceCriterion::deterministic("t", "pyttest");
        let e = evidence(&c, "exit code: 127\nsh: pyttest: command not found", vec![]);
        let failed = [FailedCheck {
            criterion: &c,
            evidence: &e,
            regression: false,
        }];
        let r = diagnose(
            TaskId::new(),
            1,
            WorkspaceVersion(1),
            &failed,
            &Context::default(),
        )
        .expect("record");
        assert_eq!(r.hypotheses[0].attribution, Attribution::EnvironmentFailure);

        let missing = TraceFailure {
            symptom: "ModuleNotFoundError: No module named 'yaml'".into(),
            error_type: Some("ModuleNotFoundError".into()),
            frames: vec![frame("app/config.py", 1, "<module>")],
        };
        let e = evidence(&c, "exit code: 1", vec![missing.clone()]);
        let failed = [FailedCheck {
            criterion: &c,
            evidence: &e,
            regression: false,
        }];
        let r = diagnose(
            TaskId::new(),
            1,
            WorkspaceVersion(1),
            &failed,
            &Context::default(),
        )
        .expect("record");
        assert!(
            r.hypotheses
                .iter()
                .any(|h| h.attribution == Attribution::DependencyFailure)
        );

        // A project module of that name is a broken import, not a dependency.
        let ctx = Context {
            top_level: ["yaml".to_owned()].into(),
            ..Context::default()
        };
        let r = diagnose(TaskId::new(), 1, WorkspaceVersion(1), &failed, &ctx).expect("record");
        assert!(
            r.hypotheses
                .iter()
                .all(|h| h.attribution != Attribution::DependencyFailure)
        );
    }

    #[test]
    fn a_regression_without_a_trace_suspects_what_changed() {
        let c = AcceptanceCriterion::deterministic("t", "make check");
        let e = evidence(&c, "exit code: 2\nFAIL: totals differ", vec![]);
        let failed = [FailedCheck {
            criterion: &c,
            evidence: &e,
            regression: true,
        }];
        let ctx = Context {
            changed: vec!["src/total.c".into(), "tests/total_test.c".into()],
            ..Context::default()
        };
        let r = diagnose(TaskId::new(), 1, WorkspaceVersion(1), &failed, &ctx).expect("record");
        let h = &r.hypotheses[0];
        assert!(
            h.statement.contains("src/total.c") && !h.statement.contains("tests/"),
            "{}",
            h.statement
        );
        assert_eq!(h.confidence, Confidence::Probable);
        assert_eq!(r.symptom, "FAIL: totals differ");
    }

    #[test]
    fn only_a_fix_at_the_origin_confirms_it() {
        let c = AcceptanceCriterion::deterministic("t", "pytest");
        let e = evidence(&c, "exit code: 1", vec![type_error("report", "report")]);
        let failed = [FailedCheck {
            criterion: &c,
            evidence: &e,
            regression: false,
        }];
        let r = diagnose(
            TaskId::new(),
            1,
            WorkspaceVersion(1),
            &failed,
            &Context::default(),
        )
        .expect("record");

        let fixed = resolve(&r, vec!["app/util.py".into()], true);
        assert!(fixed.touched_origin && fixed.verified);
        assert_eq!(fixed.confidence, Confidence::Confirmed);
        assert!(fixed.lesson.contains("the cause was in app/util.py"));

        let elsewhere = resolve(&r, vec!["app/report.py".into()], true);
        assert!(!elsewhere.touched_origin);
        assert_eq!(elsewhere.confidence, Confidence::Probable);
        assert!(
            elsewhere
                .lesson
                .contains("rather than at the suspected origin")
        );
    }

    #[test]
    fn test_files_are_recognised() {
        for p in [
            "tests/a.py",
            "pkg/test_x.py",
            "src/x_test.go",
            "web/a.test.ts",
            "conftest.py",
        ] {
            assert!(is_test_path(p), "{p}");
        }
        for p in [
            "app/util.py",
            "src/attest.rs",
            "contest.py",
            "app/latest.py",
        ] {
            assert!(!is_test_path(p), "{p}");
        }
    }
}
