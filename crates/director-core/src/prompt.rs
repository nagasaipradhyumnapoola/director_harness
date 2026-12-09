//! Prompts for the native agent and for external agent CLIs.

use std::fmt::Write as _;

use director_contracts::GoalContract;

pub const SYSTEM_PROMPT: &str = "\
You are Director's coding agent, working inside a software repository.

How to work:
- Explore before editing: list directories, search, read the relevant code.
- Reproduce the problem when you can (run the code or a test) before changing it.
- Make the smallest change that fully solves the task. Keep the existing style.
- After editing, run the relevant tests or commands to check your work.
- Paths are relative to the repository root.
- When the work is complete, call the `finish` tool with a short summary of what you changed and how you checked it.

Director runs the acceptance checks itself after you finish. Your summary is not taken as proof, so do not claim checks passed unless you ran them.";

/// Minimal prompt for the bare baseline profile (Config A).
pub const BARE_SYSTEM_PROMPT: &str = "You are a coding agent working inside a software repository. Use the `run_command` tool to inspect and edit files and to run commands. When the task is complete, call `finish` with a short summary.";

/// The first user message: objective plus how success will be judged.
pub fn task_prompt(goal: &GoalContract) -> String {
    let mut p = format!("Task:\n{}\n", goal.user_objective.trim());
    let checks: Vec<_> = goal
        .acceptance_criteria
        .iter()
        .filter_map(|c| c.check_command.as_deref())
        .collect();
    if checks.is_empty() {
        p.push_str("\nNo acceptance command was given. Check your work with the project's own tests where they exist.\n");
    } else {
        p.push_str("\nThe task is accepted only when these commands exit with status 0 (Director runs them after you finish):\n");
        for c in checks {
            let _ = writeln!(p, "- `{c}`");
        }
    }
    if !goal.protected_paths.is_empty() {
        p.push_str("
These paths are protected: they define how the work is checked. Do not change them; if one looks wrong, say so in your summary:
");
        for path in &goal.protected_paths {
            let _ = writeln!(p, "- {path}");
        }
    }
    p
}

/// One failed check, for the repair message.
pub struct CheckFailure {
    pub command: String,
    pub observed: String,
    /// It passed before any work was done: the change broke it.
    pub regression: bool,
}

/// Message sent after a failed verification, so the agent can repair.
pub fn repair_prompt(failures: &[CheckFailure]) -> String {
    let mut p = String::from(
        "Director ran the acceptance checks and some failed. Fix the cause, then finish again.\n",
    );
    if failures.iter().any(|f| f.regression) {
        p.push_str(
            "\nChecks marked REGRESSION passed before you started: your change broke \
             existing behaviour. Keep the new behaviour and restore the old one; do not \
             edit or delete the check to make it pass.\n",
        );
    }
    for f in failures {
        let mark = if f.regression { " (REGRESSION)" } else { "" };
        let _ = write!(p, "\n`{}`{mark}:\n{}\n", f.command, f.observed);
    }
    p
}

/// Added to the repair message when protected files were changed.
pub fn protected_prompt(paths: &[String]) -> String {
    let mut p = String::from(
        "\nThese files are protected: they define how the work is checked, and you \
         changed them. Restore them exactly as they were. If one is wrong, say so in \
         your summary instead of editing it:\n",
    );
    for path in paths {
        let _ = writeln!(p, "- {path}");
    }
    p
}

/// Full prompt for an external agent CLI, which runs its own loop.
pub fn external_prompt(goal: &GoalContract, repair: Option<&str>) -> String {
    let mut p = task_prompt(goal);
    p.push_str("\nWork in the current directory. Make the changes directly in the files; do not just describe them.\n");
    if let Some(r) = repair {
        p.push('\n');
        p.push_str(r);
    }
    p
}
