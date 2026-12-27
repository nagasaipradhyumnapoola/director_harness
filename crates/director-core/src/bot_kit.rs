//! Ready-made bots (parity row O-H05) and bots brought from other tools
//! (O-H03).
//!
//! An import reads a folder the user names: instructions, memory and
//! schedules. Files that hold logins or settings are never opened, lines
//! that look like a secret are left out, and every schedule arrives paused.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{Value, json};

use crate::automations::{self, Automation};
use crate::bots::{self, Bot, Paper};
use crate::prompt::clip;
use crate::schedule::{Schedule, WEBHOOK};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Template {
    pub id: &'static str,
    pub name: &'static str,
    pub purpose: &'static str,
    pub soul: &'static str,
    pub edits: bool,
    pub gather: &'static [&'static str],
    /// The schedule it comes with, and what it is asked for then.
    pub schedule: Option<(&'static str, &'static str)>,
    /// Something to ask it first.
    pub example: &'static str,
}

pub const TEMPLATES: &[Template] = &[
    Template {
        id: "bug-investigation",
        name: "Bug investigator",
        purpose: "Finds the cause of a bug and proposes the smallest fix.",
        soul: "Start from the report: what was expected, and what happened. Find the code path, \
               and name the file and line where it goes wrong. Say how sure you are and what \
               would prove it. Propose the smallest fix and a test that fails without it. Do not \
               tidy anything else.",
        edits: true,
        gather: &[],
        schedule: None,
        example: "Saving a file with an empty name crashes. Why?",
    },
    Template {
        id: "issue-triage",
        name: "Issue triage",
        purpose: "Sorts new issues: what each is, how urgent, and what is missing.",
        soul: "For each open issue give one line: its number, bug or request or question, how \
               urgent, and the part of the code it concerns. Name likely duplicates. For a bug \
               without steps to reproduce, write the question to ask. Put the most urgent first.",
        edits: false,
        gather: &["gh issue list --limit 30 --json number,title,labels,createdAt,body"],
        schedule: Some(("0 9 * * 1-5", "Triage the open issues.")),
        example: "Which open issues matter most?",
    },
    Template {
        id: "ci-failures",
        name: "CI failures",
        purpose: "Explains why a build failed and whose change broke it.",
        soul: "Read the failed step's log from its first error, not its last line. Say what \
               failed, why, and which change likely caused it. Tell a real failure from a flaky \
               one and from a broken runner. Propose the fix.",
        edits: true,
        gather: &[
            "gh run list --status failure --limit 5",
            "gh run view {n} --log-failed",
        ],
        schedule: None,
        example: "Why did the last build fail?",
    },
    Template {
        id: "standup",
        name: "Standup",
        purpose: "Sums up what changed since yesterday.",
        soul: "Write what changed since the last working day in at most eight lines, grouped by \
               what it means for users, not by commit. Then list what looks unfinished. Use only \
               what the log shows; do not guess at plans.",
        edits: false,
        gather: &[
            "git log --all --no-merges --since=\"3 days ago\" --date=iso --format=\"%h %ad %an %s\"",
        ],
        schedule: Some(("0 9 * * 1-5", "Write today's standup.")),
        example: "What changed since yesterday?",
    },
    Template {
        id: "pr-review",
        name: "Pull request review",
        purpose: "Reviews a pull request for bugs, risks and missing tests.",
        soul: "Review the change, not the style. Report only what you can point at: file, line, \
               what goes wrong and for which input. Order by harm. Say what the tests do not \
               cover. If nothing is wrong, say so in one line.",
        edits: false,
        gather: &[
            "gh pr view {n} --json number,title,body,baseRefName,files",
            "gh pr diff {n}",
        ],
        schedule: None,
        example: "Review pull request 12.",
    },
    Template {
        id: "release-notes",
        name: "Release notes",
        purpose: "Drafts release notes from what was merged.",
        soul: "Write notes for the people who use this project: what is new, what is fixed, and \
               what they must change. Leave out internal work. Name breaking changes first. Use \
               only changes in the log since the last tag.",
        edits: false,
        gather: &[
            "git tag --sort=-creatordate",
            "git log --no-merges -n 150 --format=\"%h %D %s\"",
        ],
        schedule: None,
        example: "Draft the notes for the next release.",
    },
    Template {
        id: "docs-upkeep",
        name: "Docs upkeep",
        purpose: "Finds documentation that the code has outgrown, and corrects it.",
        soul: "Compare the documentation with the code that changed lately. Correct what is now \
               wrong: commands, options, names, defaults. Do not rewrite what is still true, and \
               do not document what is not built.",
        edits: true,
        gather: &["git log --no-merges --since=\"7 days ago\" --stat --format=\"%h %s\""],
        schedule: Some((
            "0 10 * * 3",
            "Check the documentation against this week's changes.",
        )),
        example: "Is the README still right?",
    },
    Template {
        id: "deploy-watch",
        name: "Deploy watch",
        purpose: "Looks at each deploy that is reported and says whether it is healthy.",
        soul: "You are told of a deploy by a webhook. Say what was deployed and whether it went \
               well. If it failed, find the likely cause in the latest changes and say whether \
               to roll back. If it is healthy, one line is enough.",
        edits: false,
        gather: &["git log --no-merges -n 20 --format=\"%h %ad %an %s\" --date=iso"],
        schedule: Some((WEBHOOK, "A deploy was reported. Is it healthy?")),
        example: "Was the last deploy healthy?",
    },
    Template {
        id: "morning-brief",
        name: "Morning brief",
        purpose: "Says in the morning what needs the owner today.",
        soul: "Look at what changed, what is open and what waits for an answer. Name at most \
               five things that need the owner today, the most urgent first, each with its \
               number and one reason. Then one line on what can wait. Do not list \
               everything.",
        edits: false,
        gather: &[
            "git log --all --no-merges --since=\"1 day ago\" --format=\"%h %an %s\"",
            "gh pr list --limit 20 --json number,title,author,reviewDecision,updatedAt",
            "gh issue list --assignee @me --limit 20 --json number,title,updatedAt",
        ],
        schedule: Some(("0 8 * * 1-5", "What needs me today?")),
        example: "What needs me today?",
    },
    Template {
        id: "weekly-report",
        name: "Weekly report",
        purpose: "Reports what a week of work came to.",
        soul: "Write for someone who does not read code. Say what users can do now that they \
               could not a week ago, what was repaired, and what is still under way. Half a \
               page at most, with the numbers of the changes behind each point.",
        edits: false,
        gather: &[
            "git log --no-merges --since=\"7 days ago\" --format=\"%h %an %s\"",
            "gh pr list --state merged --limit 40 --json number,title,mergedAt",
        ],
        schedule: Some(("0 16 * * 5", "Write this week's report.")),
        example: "What did we get done this week?",
    },
    Template {
        id: "dependency-upkeep",
        name: "Dependency upkeep",
        purpose: "Keeps libraries up to date, a small step at a time.",
        soul: "Find libraries that are behind. Take one step at a time: first those with a \
               security fix, then small updates, and large ones only with a note of what \
               they break. Read the changes of a library before you update it. Never update \
               everything at once.",
        edits: true,
        gather: &[],
        schedule: Some((
            "0 10 * * 1",
            "Which dependencies should be updated this week?",
        )),
        example: "Which dependencies are out of date?",
    },
    Template {
        id: "security-watch",
        name: "Security watch",
        purpose: "Looks at new changes for holes before someone else finds them.",
        soul: "Look at the latest changes as an attacker would: input that is trusted too \
               early, secrets in files, missing checks of who may do what, paths and \
               commands made of text. Report only what you can show, with file, line and how \
               it would be used. Say how bad each one is. If there is nothing, say so.",
        edits: false,
        gather: &[
            "git log --no-merges --since=\"1 day ago\" -p --max-count=20 --format=\"%h %an %s\"",
        ],
        schedule: Some(("0 7 * * 1-5", "Look through yesterday's changes.")),
        example: "Is there a hole in the latest changes?",
    },
    Template {
        id: "flaky-tests",
        name: "Flaky tests",
        purpose: "Finds tests that fail now and then, and why.",
        soul: "A test that fails now and then has a cause: time, order, a shared file, the \
               network, a race. Find it in the test or in the code, and say which. Propose a \
               repair that removes the cause. Waiting longer or trying again is not a \
               repair.",
        edits: true,
        gather: &["gh run list --status failure --limit 15"],
        schedule: None,
        example: "Which tests are flaky?",
    },
    Template {
        id: "test-gaps",
        name: "Test gaps",
        purpose: "Finds what no test would notice, and writes the test.",
        soul: "Look for behaviour that could break without a test failing: errors, limits, \
               empty input, two things at once. Rank them by what a break would cost. Write \
               tests that fail when the behaviour breaks, in the style of the tests there \
               are. No tests for the sake of a number.",
        edits: true,
        gather: &["git log --no-merges --since=\"7 days ago\" --stat --format=\"%h %s\""],
        schedule: None,
        example: "What is the most important thing that no test covers?",
    },
    Template {
        id: "dead-code",
        name: "Dead code",
        purpose: "Finds code that nothing uses any more, and removes it.",
        soul: "Find functions, files, options and libraries that nothing uses. Prove each \
               one: search for its name, also in text, settings and build files. Remove one \
               group at a time and leave everything else as it is. What could be used from \
               outside is named and not removed.",
        edits: true,
        gather: &[],
        schedule: None,
        example: "What in here does nobody use any more?",
    },
    Template {
        id: "performance",
        name: "Performance",
        purpose: "Finds what makes the program slow, by measuring.",
        soul: "Measure before you say anything: name what you ran and the numbers. Find the \
               one place where most of the time goes. Propose the smallest change that \
               helps, and say how to measure that it did. Do not speed up what nobody waits \
               for.",
        edits: true,
        gather: &[],
        schedule: None,
        example: "Why does it take so long to start?",
    },
    Template {
        id: "todo-collector",
        name: "To-do collector",
        purpose: "Gathers the TODO notes in the code and says which still matter.",
        soul: "Group the notes by what they are about. For each say whether it still holds, \
               what happens if nobody does it, and how large it is. Put those first that \
               hide a bug. Name notes that are done already and can go.",
        edits: false,
        gather: &["git grep -nE \"TODO|FIXME|HACK\" -- ."],
        schedule: Some(("0 9 1 * *", "Which of the notes in the code still matter?")),
        example: "Which TODO should we do first?",
    },
    Template {
        id: "code-guide",
        name: "Code guide",
        purpose: "Answers questions about how this code works.",
        soul: "Answer the question first, in a few sentences. Then show where: file and \
               line, in the order the program runs through them. Use the words of the code. \
               If the code does not say why something is so, say that you do not know.",
        edits: false,
        gather: &[],
        schedule: None,
        example: "Where does a request go after it comes in?",
    },
    Template {
        id: "newcomer-guide",
        name: "Newcomer guide",
        purpose: "Helps someone new through their first days in this project.",
        soul: "The person asking is new here. Explain one thing at a time, without words \
               they cannot know yet, and give the exact command or file. Suggest a next \
               step. Never make them feel they should have known.",
        edits: false,
        gather: &["git ls-files"],
        schedule: None,
        example: "How do I run this on my computer?",
    },
    Template {
        id: "support-answers",
        name: "Support answers",
        purpose: "Drafts answers to people who use this project.",
        soul: "Someone who uses the project asks for help. Check the code and the \
               documentation before you answer. Say what to do, step by step, and what they \
               will see. If it is a bug, say so plainly, and what works until it is \
               repaired. Promise nothing.",
        edits: false,
        gather: &[],
        schedule: None,
        example: "Someone cannot sign in after the update. What do I tell them?",
    },
    Template {
        id: "api-changes",
        name: "API changes",
        purpose: "Notices when a change breaks those who build on this.",
        soul: "Compare what others can use before and after the change: addresses, names, \
               fields, options, defaults, errors. Say what breaks for whom, and what they \
               have to do. A new field that can be left out breaks nobody. Propose how to do \
               it without breaking anyone.",
        edits: false,
        gather: &["gh pr diff {n}"],
        schedule: None,
        example: "Does pull request 12 break anyone?",
    },
    Template {
        id: "accessibility",
        name: "Accessibility",
        purpose: "Finds what people cannot use with a keyboard or a screen reader.",
        soul: "Look at the pages and parts that people use. Report what cannot be reached \
               with the keyboard, what has no name for a screen reader, text that is too \
               faint, and movement that cannot be turned off. For each: where, who it stops, \
               and the smallest repair.",
        edits: true,
        gather: &[],
        schedule: None,
        example: "Can the settings page be used without a mouse?",
    },
    Template {
        id: "branch-upkeep",
        name: "Branch upkeep",
        purpose: "Says which branches and pull requests lie around.",
        soul: "List branches that are merged and can go, and pull requests that nobody \
               touched for two weeks. For each of those say what it waits for and who could \
               move it. Remove nothing yourself.",
        edits: false,
        gather: &[
            "git for-each-ref --sort=committerdate refs/remotes --format=\"%(refname:short) %(committerdate:relative) %(authorname)\"",
            "git branch -r --merged",
            "gh pr list --limit 40 --json number,title,updatedAt,author,isDraft",
        ],
        schedule: Some(("0 11 * * 5", "What lies around?")),
        example: "Which branches can go?",
    },
    Template {
        id: "error-reports",
        name: "Error reports",
        purpose: "Turns an error that a service reports into a cause and a repair.",
        soul: "You are told of an error by a webhook. Find the line it came from and what \
               led there. Say whether it is new, how many it may touch, and whether it can \
               wait. Group reports with the same cause. Propose the repair.",
        edits: false,
        gather: &["git log --no-merges -n 20 --format=\"%h %ad %an %s\" --date=iso"],
        schedule: Some((WEBHOOK, "An error was reported. What is behind it?")),
        example: "What causes this error?",
    },
];

pub fn template(id: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.id == id)
}

/// The largest file an import reads.
const MAX_READ: u64 = 256 * 1024;
const MAX_KEPT: usize = 18_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportedSchedule {
    pub name: String,
    pub schedule: String,
    pub tz: Option<String>,
    pub task: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Import {
    pub soul: String,
    pub memory: String,
    pub schedules: Vec<ImportedSchedule>,
    /// What was found and not brought along, and why.
    pub left_out: Vec<String>,
}

static SECRET: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)((api[_ -]?key|token|secret|passw(or)?d|credential)s?\W{0,4}\s*(is|[:=])\s*\S{6,})|\bsk-[a-z0-9_-]{12,}|\bgh[a-z]_[a-z0-9]{20,}|\bxox[a-z]-\S{10,}|\bAKIA[0-9A-Z]{12,}|-----BEGIN |\beyJ[a-z0-9_-]{20,}\.",
    )
    .ok()
});

fn looks_secret(line: &str) -> bool {
    // Without the pattern nothing can be called safe.
    SECRET.as_ref().is_none_or(|r| r.is_match(line))
}

/// A plain file of the folder itself, never what a link points at.
fn text(dir: &Path, rel: &str, left_out: &mut Vec<String>) -> Option<String> {
    let mut p = dir.to_path_buf();
    for part in rel.split('/') {
        p.push(part);
        let m = std::fs::symlink_metadata(&p).ok()?;
        if m.file_type().is_symlink() {
            left_out.push(format!("{rel}: a link"));
            return None;
        }
    }
    let m = std::fs::metadata(&p)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    if m.len() > MAX_READ {
        left_out.push(format!("{rel}: larger than {} KB", MAX_READ / 1024));
        return None;
    }
    match std::fs::read_to_string(&p) {
        Ok(t) => Some(t),
        Err(_) => {
            left_out.push(format!("{rel}: not readable as text"));
            None
        }
    }
}

/// `text` without lines that look like a secret, or that hide characters.
fn clean(name: &str, text: &str, left_out: &mut Vec<String>) -> String {
    let mut dropped = 0;
    let kept: Vec<&str> = text
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|l| {
            let bad = looks_secret(l) || !crate::advisor::hidden_chars(l).is_empty();
            dropped += usize::from(bad);
            !bad
        })
        .collect();
    if dropped > 0 {
        left_out.push(format!(
            "{name}: {dropped} line(s) that look like a secret or hold hidden characters"
        ));
    }
    kept.join("\n").trim().to_owned()
}

/// Whether a line of it looks like a secret.
pub fn has_secrets(text: &str) -> bool {
    text.lines().any(looks_secret)
}

/// An answer that leaves for a service, without lines that look like a
/// secret.
pub fn without_secrets(text: &str) -> String {
    text.lines()
        .map(|l| {
            if looks_secret(l) {
                "(a line that looks like a secret was left out)"
            } else {
                l
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn slug(name: &str, n: usize) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let s: String = s.chars().take(50).collect();
    if s.is_empty() {
        format!("imported-{n}")
    } else {
        s
    }
}

/// Every so many minutes, as a schedule Director has.
fn every(minutes: u64) -> Option<String> {
    match minutes {
        0 => None,
        m if m < 60 && 60 % m == 0 => Some(format!("*/{m} * * * *")),
        m if m % (24 * 60) == 0 => Some(format!("RRULE:FREQ=DAILY;INTERVAL={}", m / (24 * 60))),
        m if m % 60 == 0 => Some(format!("RRULE:FREQ=HOURLY;INTERVAL={}", m / 60)),
        _ => None,
    }
}

fn once(v: &Value) -> Option<String> {
    let t = match v {
        Value::String(s) => chrono::DateTime::parse_from_rfc3339(s)
            .ok()?
            .with_timezone(&chrono::Utc),
        v => chrono::DateTime::from_timestamp_millis(v.as_i64()?)?,
    };
    Some(t.format("at %Y-%m-%d %H:%M").to_string())
}

/// The schedule of a job: its text and, for a time without a zone of its
/// own, the zone.
fn when(job: &Value, zone: Option<&str>) -> Option<(String, Option<String>)> {
    let s = &job["schedule"];
    let tz = [&s["tz"], &s["timezone"], &job["tz"], &job["timezone"]]
        .into_iter()
        .find_map(Value::as_str)
        .or(zone)
        .filter(|z| !z.is_empty())
        .map(str::to_owned);
    let cron = [s, &s["expr"], &s["cron"], &job["cron"], &job["expr"]]
        .into_iter()
        .find_map(Value::as_str);
    if let Some(c) = cron {
        return Some((c.trim().to_owned(), tz));
    }
    for k in ["at", "atMs", "run_at"] {
        if let Some(t) = once(&s[k]) {
            return Some((t, Some("UTC".into())));
        }
    }
    let minutes = s["minutes"]
        .as_u64()
        .or_else(|| s["everyMs"].as_u64().map(|ms| ms / 60_000));
    minutes.and_then(every).map(|e| (e, tz))
}

fn jobs(name: &str, text: &str, out: &mut Import) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        out.left_out.push(format!("{name}: not JSON"));
        return;
    };
    let zone = v["timezone"].as_str();
    let list = v.as_array().or_else(|| v["jobs"].as_array());
    let now = chrono::Utc::now();
    for (n, j) in list.into_iter().flatten().take(100).enumerate() {
        let label = j["name"].as_str().or(j["id"].as_str()).unwrap_or("a job");
        let label = clip(&label.replace(char::is_control, " "), 80);
        let task = [
            &j["prompt"],
            &j["payload"]["message"],
            &j["payload"]["text"],
            &j["message"],
        ]
        .into_iter()
        .find_map(Value::as_str)
        .unwrap_or_default();
        let task = clean(&label, task, &mut out.left_out);
        if task.is_empty() {
            out.left_out
                .push(format!("schedule {label}: it has no task in words"));
            continue;
        }
        let Some((schedule, tz)) = when(j, zone) else {
            out.left_out.push(format!(
                "schedule {label}: its time is of a kind Director has not"
            ));
            continue;
        };
        if let Err(e) = Schedule::parse(&schedule, tz.as_deref(), now) {
            out.left_out.push(format!("schedule {label}: {e}"));
            continue;
        }
        let mut name = slug(&label, n + 1);
        if out.schedules.iter().any(|s| s.name == name) {
            name = format!("{name}-{}", n + 1);
        }
        out.schedules.push(ImportedSchedule {
            name,
            schedule,
            tz,
            task: clip(&task, 8000),
        });
    }
}

/// What there is to bring from `dir`: a Hermes home, an OpenClaw home or
/// its workspace, or any folder with a `SOUL.md`.
pub fn import(dir: &Path) -> Result<Import, String> {
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    let mut out = Import::default();
    let mut soul = Vec::new();
    let mut memory = Vec::new();
    for sub in ["", "workspace/"] {
        for f in ["SOUL.md", "IDENTITY.md", "AGENTS.md"] {
            let name = format!("{sub}{f}");
            if let Some(t) = text(dir, &name, &mut out.left_out) {
                soul.push(clean(&name, &t, &mut out.left_out));
            }
        }
        for f in [
            "USER.md",
            "MEMORY.md",
            "memories/USER.md",
            "memories/MEMORY.md",
        ] {
            let name = format!("{sub}{f}");
            if let Some(t) = text(dir, &name, &mut out.left_out) {
                // Hermes keeps its entries apart with this sign.
                let t = clean(&name, &t, &mut out.left_out);
                memory.extend(
                    t.split('\u{a7}')
                        .map(|e| e.trim().to_owned())
                        .filter(|e| !e.is_empty()),
                );
            }
        }
        if dir.join(sub).join("skills").is_dir() {
            out.left_out.push(format!(
                "{sub}skills: add the ones you want with `director skills`"
            ));
        }
    }
    for f in ["cron/jobs.json", "jobs.json"] {
        if let Some(t) = text(dir, f, &mut out.left_out) {
            jobs(f, &t, &mut out);
        }
    }
    let mut fit = |what: &str, parts: Vec<String>| {
        let all = parts
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if all.len() > MAX_KEPT {
            out.left_out
                .push(format!("{what}: what is past {MAX_KEPT} bytes"));
        }
        clip(&all, MAX_KEPT)
    };
    let soul = fit("instructions", soul);
    let memory = fit("memory", memory);
    out.soul = soul;
    out.memory = memory;
    if out.soul.is_empty() && out.memory.is_empty() && out.schedules.is_empty() {
        return Err(format!(
            "{} has no SOUL.md, MEMORY.md or cron/jobs.json to bring along",
            dir.display()
        ));
    }
    Ok(out)
}

/// Makes a bot, or changes one: what `fields` does not name stays as it
/// was, or as its template has it.
pub fn save(
    state: &Path,
    fields: &Value,
    soul: Option<&str>,
    only_new: bool,
    with_schedule: bool,
) -> Result<Bot, String> {
    let name = fields["name"].as_str().unwrap_or_default();
    bots::check_name(name)?;
    let old = bots::load(state, name).ok();
    if only_new && old.is_some() {
        return Err(format!("there already is a bot {name}"));
    }
    let kit = match fields["template"].as_str() {
        Some(t) => Some(template(t).ok_or_else(|| format!("there is no template {t:?}"))?),
        None => None,
    }
    .filter(|_| old.is_none());
    let mut v = match (&old, kit) {
        (Some(o), _) => json!(o),
        (None, Some(t)) => json!({
            "purpose": t.purpose, "edits": t.edits, "gather": t.gather,
        }),
        (None, None) => json!({}),
    };
    for (k, x) in fields.as_object().into_iter().flatten() {
        v[k] = x.clone();
    }
    v["created_at"] = json!(old.as_ref().map_or_else(chrono::Utc::now, |o| o.created_at));
    let bot: Bot = serde_json::from_value(v).map_err(|e| e.to_string())?;
    bots::save(state, &bot)?;
    if let Some(t) = soul.or(kit.map(|t| t.soul)) {
        bots::write_paper(state, name, Paper::Soul, t)?;
    }
    if let Some((when, task)) = kit.and_then(|t| t.schedule).filter(|_| with_schedule) {
        add_schedule(state, name, name, (when, None), task, true)?;
    }
    Ok(bot)
}

/// Gives a bot a schedule, from now on.
fn add_schedule(
    state: &Path,
    name: &str,
    bot: &str,
    (when, tz): (&str, Option<&str>),
    task: &str,
    enabled: bool,
) -> Result<(), String> {
    let _held = automations::hold(state)?;
    let mut all = automations::load(state)?;
    if all.iter().any(|a| a.name == name) {
        return Err(format!("there already is an automation called {name}"));
    }
    let now = chrono::Utc::now();
    let a: Automation = serde_json::from_value(json!({
        "name": name, "schedule": when, "tz": tz, "task": task, "bot": bot,
        "enabled": enabled, "created_at": now, "handled": now,
    }))
    .map_err(|e| e.to_string())?;
    a.check()?;
    all.push(a);
    automations::save(state, &all)
}

/// Makes a bot of what [`import`] finds in `from`. It only looks until the
/// user says otherwise, and its schedules wait for the user to start them.
pub fn bring(state: &Path, from: &Path, fields: &Value) -> Result<(Bot, Import), String> {
    let mut i = import(from)?;
    let bot = save(state, fields, Some(&i.soul), true, false)?;
    bots::write_paper(state, &bot.name, Paper::Memory, &i.memory)?;
    for j in &i.schedules {
        let name = format!("{}-{}", bot.name, j.name);
        let when = (j.schedule.as_str(), j.tz.as_deref());
        if let Err(e) = add_schedule(state, &name, &bot.name, when, &j.task, false) {
            i.left_out.push(format!("schedule {}: {e}", j.name));
        }
    }
    Ok((bot, i))
}

/// Removes a bot, its schedules, and its place in rooms.
pub fn retire(home: &Path, state: &Path, project: &str, name: &str) -> Result<(), String> {
    bots::remove(state, name)?;
    automations::change(state, |all| all.retain(|a| a.bot.as_deref() != Some(name)))?;
    for mut r in bots::rooms(home)? {
        let before = r.members.len();
        r.members.retain(|m| m.project != project || m.bot != name);
        if r.members.len() != before {
            bots::save_room(home, r)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_template_makes_a_bot_that_is_allowed() {
        assert_eq!(TEMPLATES.len(), 24);
        for (n, t) in TEMPLATES.iter().enumerate() {
            assert!(
                TEMPLATES[..n]
                    .iter()
                    .all(|o| o.id != t.id && o.name != t.name)
            );
            crate::bots::check_name(t.id).expect(t.id);
            assert!(!t.soul.is_empty() && !t.example.is_empty());
            if let Some((when, task)) = t.schedule {
                Schedule::parse(when, None, chrono::Utc::now()).expect(t.id);
                assert!(!task.is_empty());
            }
        }
    }

    #[test]
    fn an_import_brings_words_and_schedules_and_no_secrets() {
        let t = tempfile::tempdir().expect("tmp");
        let put = |f: &str, s: &str| {
            let p = t.path().join(f);
            std::fs::create_dir_all(p.parent().expect("dir")).expect("mkdir");
            std::fs::write(p, s).expect("write");
        };
        put("SOUL.md", "Be brief.\nAPI key: abcdef123456\nBe kind.");
        put("memories/MEMORY.md", "Uses pnpm\n\u{a7}\nDeploys on Friday");
        put(".env", "LOGIN=hunter2hunter2");
        put(
            "cron/jobs.json",
            r#"{"timezone": "Europe/Paris", "jobs": [
                {"name": "Morning brief", "prompt": "Sum up the news",
                 "schedule": {"kind": "cron", "expr": "0 7 * * *"}},
                {"name": "Often", "payload": {"message": "look"},
                 "schedule": {"kind": "every", "everyMs": 7200000}},
                {"name": "Once", "prompt": "go",
                 "schedule": {"kind": "at", "at": "2027-01-02T03:04:00Z"}},
                {"name": "Script", "script": "x.py",
                 "schedule": {"kind": "cron", "expr": "0 7 * * *"}},
                {"name": "Odd", "prompt": "x", "schedule": {"kind": "cron", "expr": "@reboot"}}]}"#,
        );
        let i = import(t.path()).expect("import");
        assert_eq!(i.soul, "Be brief.\nBe kind.");
        assert_eq!(i.memory, "Uses pnpm\n\nDeploys on Friday");
        let got: Vec<_> = i
            .schedules
            .iter()
            .map(|s| (s.name.as_str(), s.schedule.as_str(), s.tz.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("morning-brief", "0 7 * * *", Some("Europe/Paris")),
                (
                    "often",
                    "RRULE:FREQ=HOURLY;INTERVAL=2",
                    Some("Europe/Paris")
                ),
                ("once", "at 2027-01-02 03:04", Some("UTC")),
            ]
        );
        assert_eq!(i.left_out.len(), 3, "{:?}", i.left_out);
        assert!(!format!("{i:?}").contains("hunter2"));
        let empty = tempfile::tempdir().expect("tmp");
        assert!(import(empty.path()).is_err());
    }
}
