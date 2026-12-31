use std::path::Path;
use std::process::Command;
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Local};

use crate::night::AgentState;
use crate::tasks::{Status, Task};
use crate::util;

fn status_word(t: &Task) -> &'static str {
    match t.status {
        Status::Done => "done",
        Status::Failed => "gave up",
        _ if t.runs == 0 => "not started",
        _ if t.state_file("SPEC.md").is_file() => "in progress",
        _ => "grilled halfway",
    }
}

/// `1 run`, `3 runs`: the count with its noun, plural unless the count is one.
pub(crate) fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn excerpt(path: &Path, lines: usize) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let excerpt = text
        .lines()
        .skip_while(|line| line.trim().is_empty())
        .take(lines)
        .collect::<Vec<_>>()
        .join("\n");
    (!excerpt.is_empty()).then_some(excerpt)
}

fn strip_marks(line: &str) -> String {
    line.replace("**", "")
        .trim()
        .trim_start_matches(['#', '>', '-', '*', ' '])
        .trim_end_matches(['*', ' '])
        .to_string()
}

/// Where the bracket that ends `text` opens, matching nested brackets: `(` in `a? (b (c))`.
fn closing_bracket_start(text: &str) -> Option<usize> {
    if !text.ends_with(')') {
        return None;
    }
    let mut depth = 0usize;
    for (i, c) in text.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn question_text(line: &str) -> Option<String> {
    let mut t = strip_marks(line);
    // `1. Which stack? (decides the rest)`: a note in brackets after the question mark. The
    // note is the whole bracket that closes the line, nested brackets included.
    if !t.ends_with('?')
        && let Some(open) = closing_bracket_start(&t)
        && t[..open].trim_end().ends_with('?')
    {
        t = strip_marks(t[..open].trim_end());
    }
    if !t.ends_with('?') {
        return None;
    }
    let asked = t.strip_prefix(['Q', 'q']);
    let rest = asked.unwrap_or(&t);
    let digits = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    // `1.`, `1)`, `Q1:`, `1/`, and dashes: `### Q1 — Who is it for?`, `5 - Who pays?`.
    let after = digits.trim_start();
    let body = after.trim_start_matches(['.', ')', ':', '/', '-', '\u{2013}', '\u{2014}']);
    let mark = &after[..after.len() - body.len()];
    // `1)` and `Q1:` number the question even right before a digit: `1)2FA or passwords?`.
    let certain = mark.contains(')') || (asked.is_some() && mark.contains(':'));
    // Without a mark the digits belong to the question, as in `2FA or passwords?`. So do those
    // of `1.5 hours`, `24/7` and `2-way`.
    let numbered = digits.len() < rest.len()
        && !mark.is_empty()
        && (certain || !body.starts_with(|c: char| c.is_ascii_digit()))
        && (mark != "-" || body.starts_with(char::is_whitespace));
    let t = if numbered { body } else { t.as_str() };
    Some(t.trim().to_string())
}

fn guess_note(line: &str) -> Option<String> {
    // Agents write the mark in many ways: `**Source:** guess`, `*Source:* guess`,
    // `Source: _guess_ — ask …`. Emphasis is skipped on both sides of the colon.
    let emphasis = ['*', '_'];
    let t = strip_marks(line);
    let t = t.trim_start_matches(emphasis);
    let head = t.get(..6)?;
    if !head.eq_ignore_ascii_case("source") {
        return None;
    }
    let value = t[6..]
        .trim_start_matches(emphasis)
        .strip_prefix(':')?
        .trim_start_matches(|c: char| emphasis.contains(&c) || c.is_whitespace());
    // The whole first word decides: `guess`, `guessed` or `none`, but not a file such as
    // `guesses.md` or `nonexistent.md`.
    let word_len = value
        .find(|c: char| !c.is_alphanumeric())
        .unwrap_or(value.len());
    let word = value[..word_len].to_lowercase();
    if !matches!(word.as_str(), "guess" | "guessed" | "guesswork" | "none") {
        return None;
    }
    let after = &value[word_len..];
    if after.starts_with(['.', '/']) && after[1..].starts_with(|c: char| c.is_alphanumeric()) {
        return None;
    }
    // `_guess_notes.md_` is a file name in emphasis: the `_` after the word joins it to more
    // of the name instead of closing the mark.
    let unmarked = after.trim_start_matches(emphasis);
    if unmarked.len() < after.len() && unmarked.starts_with(|c: char| c.is_alphanumeric()) {
        return None;
    }
    let trimmed = unmarked
        .trim_start_matches(|c: char| {
            [',', ':', ';', '.', '-', '\u{2013}', '\u{2014}'].contains(&c) || c.is_whitespace()
        })
        .trim_end_matches(|c: char| ['*', '_'].contains(&c) || c.is_whitespace());
    let note = if let Some(inner) = trimmed.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        inner.trim()
    } else {
        trimmed
    };
    Some(note.to_string())
}

/// Answers in a GRILL.md marked `Source: guess`, each with the question it answers and what would settle it.
pub(crate) fn guesses(grill: &str) -> Vec<(Option<String>, String)> {
    let mut found = Vec::new();
    let mut question = None;
    // The open fence's (marker char, run length): a 4-backtick block only ends at 4+ backticks
    // with nothing but whitespace after them, and inline ```code``` never opens a fence.
    let mut fence: Option<(char, usize)> = None;
    for line in grill.lines() {
        let trimmed = line.trim_start();
        if let Some((open_ch, open_width)) = fence {
            let run = trimmed.chars().take_while(|&c| c == open_ch).count();
            if run >= open_width && trimmed[run..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if let Some(first) = trimmed.chars().next().filter(|&c| c == '`' || c == '~') {
            let run = trimmed.chars().take_while(|&c| c == first).count();
            let rest = &trimmed[run..];
            if run >= 3 && (first == '~' || !rest.contains('`')) {
                fence = Some((first, run));
                continue;
            }
        }
        // A `Source:` line can end in a question of its own (`Source: guess, which stack?`):
        // it is still the source of the answer above, not the next question.
        if let Some(note) = guess_note(line) {
            found.push((question.clone(), note));
        } else if let Some(q) = question_text(line) {
            question = Some(q);
        }
    }
    found
}

fn agent_end_state(a: &AgentState, end: DateTime<Local>) -> String {
    if a.retired && a.failures_in_row >= 3 {
        "stopped after failures".to_string()
    } else if a.retired && a.weekly_reserved {
        "kept its weekly reserve".to_string()
    } else if let Some(note) = &a.stop_note {
        note.clone()
    } else if a.retired && a.morning_reserved {
        "kept its morning reserve".to_string()
    } else if a.offline {
        "could not reach the network".to_string()
    } else if let Some(u) = a.blocked_until.filter(|u| *u > end) {
        // A weekly window can reset days after the night: then the day is named too, so
        // `until Wed 09:00` does not read as this morning.
        if u.date_naive() == end.date_naive() {
            format!("at its limit until {}", u.format("%H:%M"))
        } else {
            format!("at its limit until {}", u.format("%a %H:%M"))
        }
    } else {
        "had budget left".to_string()
    }
}

/// What `## Work` says when the night picked nothing, so the report is not a bare heading.
pub(crate) const NOTHING_PICKED: &str = "\nNothing was picked tonight. Pin something with `sleepytoken pin \"...\"` or add ideas to your notes.\n";

/// Everything the morning report says, collected once so `REPORT.md` and `REPORT.pdf` cannot
/// disagree.
pub(crate) struct ReportData {
    pub date: String,
    pub start: String,
    pub end: String,
    pub runs: u32,
    pub limits: u32,
    pub done: usize,
    pub in_progress: usize,
    pub gave_up: usize,
    pub waiting: Vec<Waiting>,
    pub guesses: Vec<Guesses>,
    pub agents: Vec<AgentRow>,
    pub tasks: Vec<TaskEntry>,
}

/// A task stopped at something only the user can do.
pub(crate) enum Waiting {
    Question {
        title: String,
        folder: String,
        id: String,
        text: String,
        answer_command: String,
    },
    Unreadable {
        title: String,
        folder: String,
        error: String,
    },
}

/// The guessed answers of one task, each a question and what would settle it.
pub(crate) struct Guesses {
    pub title: String,
    pub grill: String,
    pub items: Vec<(String, String)>,
}

pub(crate) struct AgentRow {
    pub name: String,
    pub runs: u32,
    pub minutes: i64,
    pub limits: u32,
    pub state: String,
}

pub(crate) struct TaskEntry {
    pub title: String,
    pub status: &'static str,
    pub why: String,
    pub from: Vec<String>,
    pub folder: String,
    /// The branch and repository of a fix.
    pub branch: Option<(String, String)>,
    pub agents: Vec<String>,
    pub runs: u32,
    pub summary: Option<String>,
    pub next: NextSteps,
}

/// The commands that keep, continue or discard a task's work.
pub(crate) enum NextSteps {
    Branch {
        keep: String,
        resume: String,
        discard: String,
    },
    Folder {
        resume: String,
        folder: String,
    },
}

/// What the user must know before running the `keep` command of a fix.
pub(crate) const KEEP_NOTE: &str = "its checkpoint commits skipped your `pre-commit` and `commit-msg` hooks, so run those checks before you merge";
/// What to do when the `discard` command of a fix is refused, and what it leaves behind.
pub(crate) const DISCARD_NOTE: &str = "If Git reports a dirty worktree, review its changes, move any files you want to keep, and remove only the unwanted files before retrying. After your last fix there, remove only the lines sleepytoken added to its `.git/info/exclude` (`.sleepytoken/` and the `/.aider` ones); leave rules that were there before.";
pub(crate) const POWERSHELL_NOTE: &str = "Use PowerShell 7 for Keep and Discard.";

impl ReportData {
    pub(crate) fn collect(
        tasks: &[Task],
        agents: &[AgentState],
        start: DateTime<Local>,
        end: DateTime<Local>,
    ) -> Self {
        let mut waiting = Vec::new();
        for t in tasks {
            let folder = util::tilde(&t.dir);
            let list = match crate::questions::read(&t.questions_path()) {
                Ok(list) => list,
                Err(error) => {
                    waiting.push(Waiting::Unreadable {
                        title: t.title.clone(),
                        folder,
                        error,
                    });
                    continue;
                }
            };
            for q in list.into_iter().filter(|q| q.blocking && !q.answered()) {
                waiting.push(Waiting::Question {
                    title: t.title.clone(),
                    folder: folder.clone(),
                    answer_command: crate::questions::answer_command(&t.dir, &q.id),
                    id: q.id,
                    text: q.text,
                });
            }
        }

        let guessed = tasks
            .iter()
            .filter_map(|t| {
                let path = t.state_file("GRILL.md");
                let grill = std::fs::read_to_string(&path).ok()?;
                let items: Vec<(String, String)> = guesses(&grill)
                    .into_iter()
                    .map(|(q, note)| {
                        let q = q.unwrap_or_else(|| "an answer with no question above it".into());
                        (q, note)
                    })
                    .collect();
                (!items.is_empty()).then(|| Guesses {
                    title: t.title.clone(),
                    grill: util::tilde(&path),
                    items,
                })
            })
            .collect();

        ReportData {
            date: start.format("%Y-%m-%d").to_string(),
            start: start.format("%H:%M").to_string(),
            end: end.format("%H:%M").to_string(),
            runs: agents.iter().map(|a| a.runs).sum(),
            limits: agents.iter().map(|a| a.limits).sum(),
            done: tasks.iter().filter(|t| t.status == Status::Done).count(),
            in_progress: tasks
                .iter()
                .filter(|t| t.status == Status::Pending && t.runs > 0)
                .count(),
            gave_up: tasks.iter().filter(|t| t.status == Status::Failed).count(),
            waiting,
            guesses: guessed,
            agents: agents
                .iter()
                .map(|a| AgentRow {
                    name: a.agent.name.clone(),
                    runs: a.runs,
                    minutes: (a.worked.num_seconds() + 30) / 60,
                    limits: a.limits,
                    state: agent_end_state(a, end),
                })
                .collect(),
            tasks: tasks.iter().map(task_entry).collect(),
        }
    }

    /// `, 1 gave up`, or nothing: a night where every task gave up must not read like one with
    /// nothing to do.
    fn gave_up_note(&self) -> String {
        if self.gave_up > 0 {
            format!(", {} gave up", self.gave_up)
        } else {
            String::new()
        }
    }

    fn guess_count(&self) -> usize {
        self.guesses.iter().map(|g| g.items.len()).sum()
    }

    /// The one line under the title.
    pub(crate) fn headline(&self) -> String {
        format!(
            "{} → {} · {} · {} · {} · {} done, {} in progress{}",
            self.start,
            self.end,
            count(self.agents.len(), "agent", "agents"),
            count(self.runs as usize, "run", "runs"),
            count(self.limits as usize, "limit hit", "limits hit"),
            self.done,
            self.in_progress,
            self.gave_up_note(),
        )
    }

    fn markdown(&self) -> String {
        let mut s = format!(
            "# sleepytoken · night of {}\n\n{}\n\n",
            self.date,
            self.headline()
        );
        // What stopped at a decision: read before the rest, because it is the one thing the user
        // has to do something about.
        if !self.waiting.is_empty() {
            s.push_str("## Waiting on you\n\nThese tasks stopped at a decision an agent would not make alone. Answer it and the next night carries on.\n");
            for w in &self.waiting {
                match w {
                    Waiting::Question {
                        title,
                        folder,
                        id,
                        text,
                        answer_command,
                    } => s.push_str(&format!(
                        "\n- **{title}** (`{folder}`): {id} {text}\n  Answer it: `{answer_command}`\n"
                    )),
                    Waiting::Unreadable {
                        title,
                        folder,
                        error,
                    } => s.push_str(&format!(
                        "\n- **{title}** (`{folder}`): its `QUESTIONS.md` cannot be read ({error}). Fix or delete it and the task goes on.\n"
                    )),
                }
            }
            s.push('\n');
        }

        let guessed = self.guess_count();
        if guessed > 0 {
            s.push_str(&format!(
                "## Guessed answers\n\nNothing in your notes, sessions or files backed {}, so the agent decided on its own. Check {} first.\n",
                if guessed == 1 { "this answer" } else { "these answers" },
                if guessed == 1 { "it" } else { "them" },
            ));
            for group in &self.guesses {
                s.push_str(&format!("\n{} (`{}`):\n\n", group.title, group.grill));
                for (q, note) in &group.items {
                    if note.is_empty() {
                        s.push_str(&format!("- {q}\n"));
                    } else {
                        s.push_str(&format!("- {q} Would settle it: {note}\n"));
                    }
                }
            }
            s.push('\n');
        }

        s.push_str("## Agents\n\n| Agent | Runs | Minutes | Limits hit | At the end |\n|---|---|---|---|---|\n");
        for a in &self.agents {
            s.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                a.name, a.runs, a.minutes, a.limits, a.state
            ));
        }
        s.push_str("\n## Work\n");
        if self.tasks.is_empty() {
            s.push_str(NOTHING_PICKED);
        }
        for (n, t) in self.tasks.iter().enumerate() {
            s.push_str(&format!("\n### {}. {} ({})\n\n", n + 1, t.title, t.status));
            if !t.why.is_empty() {
                s.push_str(&format!("- Why: {}\n", t.why));
            }
            if !t.from.is_empty() {
                s.push_str(&format!("- Came from: {}\n", t.from.join(", ")));
            }
            s.push_str(&format!("- Folder: `{}`\n", t.folder));
            if let Some((branch, repo)) = &t.branch {
                s.push_str(&format!(
                    "- Branch: `{branch}` in `{repo}` (local only, nothing pushed)\n"
                ));
            }
            if !t.agents.is_empty() {
                s.push_str(&format!(
                    "- Worked on by: {} ({})\n",
                    t.agents.join(", "),
                    count(t.runs as usize, "run", "runs")
                ));
            }
            if let Some(summary) = &t.summary {
                s.push('\n');
                for line in summary.lines() {
                    s.push_str(&format!("> {line}\n"));
                }
            }
            s.push('\n');
            match &t.next {
                NextSteps::Branch {
                    keep,
                    resume,
                    discard,
                } => {
                    if cfg!(windows) {
                        s.push_str(&format!("{POWERSHELL_NOTE}\n\n"));
                    }
                    s.push_str(&format!(
                        "Keep: `{keep}` and merge it yourself ({KEEP_NOTE}) · Continue: `{resume}` · Discard: `{discard}`. {DISCARD_NOTE}\n"
                    ));
                }
                NextSteps::Folder { resume, folder } => s.push_str(&format!(
                    "Keep: it is already in the folder · Continue: `{resume}` · Discard: delete `{folder}`\n"
                )),
            }
        }
        s
    }
}

fn task_entry(t: &Task) -> TaskEntry {
    let folder = util::tilde(&t.dir);
    // Continue sits in double quotes, where single quotes would become part of the path, so it
    // takes the plain path as a build task does.
    let resume = format!("sleepytoken pin \"continue {folder}\"");
    let next = match (&t.branch, &t.repo) {
        (Some(b), Some(repo)) => {
            let repo = util::shell_path(repo);
            NextSteps::Branch {
                keep: format!("git -C {repo} log {b}"),
                resume,
                discard: format!(
                    "git -C {repo} worktree remove {dir} && git -C {repo} branch -D {b}",
                    dir = util::shell_path(&t.dir)
                ),
            }
        }
        _ => NextSteps::Folder {
            resume,
            folder: folder.clone(),
        },
    };
    TaskEntry {
        title: t.title.clone(),
        status: status_word(t),
        why: t.why.clone(),
        from: t.from.clone(),
        branch: match (&t.branch, &t.repo) {
            (Some(b), Some(repo)) => Some((b.clone(), util::tilde(repo))),
            _ => None,
        },
        folder,
        agents: t.agents.clone(),
        runs: t.runs,
        summary: excerpt(&t.state_file("DONE.md"), 20)
            .or_else(|| excerpt(&t.state_file("NOTES.md"), 12)),
        next,
    }
}

/// Puts `REPORT.pdf` next to `REPORT.md`, whole or not at all. A failure is said and nothing
/// more: it never costs the night or the Markdown report.
fn write_pdf(night: &Path, data: &ReportData) {
    let path = night.join("REPORT.pdf");
    let tmp = night.join(".REPORT.pdf.tmp");
    let written = std::panic::catch_unwind(|| crate::pdf::render(data))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the PDF library panicked")))
        .and_then(|bytes| {
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, &path)?;
            Ok(())
        });
    let Err(err) = written else {
        return;
    };
    drop(std::fs::remove_file(&tmp));
    // An older PDF would be taken for this night's.
    let outdated = match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            " · the REPORT.pdf that is there is outdated"
        }
        _ => "",
    };
    crate::ui::fail(&format!(
        "could not write {}: {err:#}{outdated}",
        util::tilde(&path)
    ));
}

/// Writes the night's report and returns its one-line summary. With `pdf`, a PDF as well.
pub fn write(
    night: &Path,
    tasks: &[Task],
    agents: &[AgentState],
    start: DateTime<Local>,
    end: DateTime<Local>,
    pdf: bool,
) -> Result<String> {
    let data = ReportData::collect(tasks, agents, start, end);
    let path = night.join("REPORT.md");
    std::fs::write(&path, data.markdown())?;
    if pdf {
        write_pdf(night, &data);
    }
    let guessed = data.guess_count();
    let to_check = if guessed > 0 {
        format!(", {} to check", count(guessed, "guess", "guesses"))
    } else {
        String::new()
    };
    Ok(format!(
        "{} done, {} in progress{}, {}, {}{to_check} · {}",
        data.done,
        data.in_progress,
        data.gave_up_note(),
        count(data.runs as usize, "run", "runs"),
        count(data.limits as usize, "limit hit", "limits hit"),
        util::tilde(&path)
    ))
}

pub(crate) fn valid_notify_url(url: &str) -> Option<&str> {
    let url = url.trim();
    if url.starts_with("https://") || url.starts_with("http://") {
        Some(url)
    } else {
        None
    }
}

pub fn notify(summary: &str, notify_url: Option<&str>) -> bool {
    if std::env::var_os("SLEEPYTOKEN_NO_NOTIFY").is_none() && !cfg!(test) {
        if cfg!(target_os = "macos") && util::which("osascript").is_some() {
            let _ = util::run_capture(
                Command::new("osascript").args([
                    "-e",
                    "on run argv",
                    "-e",
                    r#"display notification (item 1 of argv) with title "sleepytoken""#,
                    "-e",
                    "end run",
                    "--",
                    summary,
                ]),
                Duration::from_secs(10),
            );
        } else if cfg!(target_os = "linux") && util::which("notify-send").is_some() {
            let _ = util::run_capture(
                Command::new("notify-send").args(["--", "sleepytoken", summary]),
                Duration::from_secs(10),
            );
        }
    }
    let Some(url) = notify_url.and_then(valid_notify_url) else {
        return false;
    };
    let ok = util::which("curl").is_some()
        && util::run_capture(
            Command::new("curl").args([
                "--fail",
                "-sS",
                "--max-time",
                "10",
                "-H",
                "Title: sleepytoken",
                "--data-binary",
                summary,
                "--",
                url,
            ]),
            Duration::from_secs(15),
        )
        .is_some_and(|out| out.ok);
    if !ok {
        eprintln!("could not send the summary to {url}");
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn agent_state(name: &str, runs: u32, limits: u32) -> AgentState {
        AgentState {
            agent: crate::agents::Agent {
                name: name.into(),
                command: vec![],
                limit_patterns: vec![],
                sessions: vec![],
                usage: crate::agents::UsageKind::None,
                reserve_percent: None,
                weekly_reserve_percent: None,
                daily_requests: None,
                stop: None,
                path: None,
                like: None,
                env: Vec::new(),
            },
            usage: crate::usage::Usage::default(),
            blocked_until: None,
            offline: false,
            stop_until: None,
            stop_next_check: None,
            stop_note: None,
            runs,
            limits,
            failures_in_row: 0,
            retired: false,
            morning_reserved: false,
            weekly_reserved: false,
            worked: chrono::Duration::zero(),
        }
    }

    #[cfg(unix)]
    const PINNED: &str = r#"# sleepytoken · night of 2026-12-08

23:00 → 07:30 · 2 agents · 4 runs · 1 limit hit · 1 done, 1 in progress

## Waiting on you

These tasks stopped at a decision an agent would not make alone. Answer it and the next night carries on.

- **Menu bar moon** (`$NIGHT/menu-bar`): Q1 Pay for a developer account?
  Answer it: `sleepytoken answer $NIGHT/menu-bar Q1 "..."`

## Guessed answers

Nothing in your notes, sessions or files backed this answer, so the agent decided on its own. Check it first.

Menu bar moon (`$NIGHT/menu-bar/GRILL.md`):

- Which stack? Would settle it: ask which one you use

## Agents

| Agent | Runs | Minutes | Limits hit | At the end |
|---|---|---|---|---|
| claude | 3 | 42 | 1 | had budget left |
| codex | 1 | 0 | 0 | had budget left |

## Work

### 1. Fix the login loop (done)

- Why: came up twice
- Came from: notes/ideas.md:2
- Folder: `$NIGHT/fix-login`
- Branch: `sleepytoken/2026-12-08-fix-login` in `/work/app` (local only, nothing pushed)
- Worked on by: claude, codex (2 runs)

> # Done
> 
> The loop is fixed.

Keep: `git -C /work/app log sleepytoken/2026-12-08-fix-login` and merge it yourself (its checkpoint commits skipped your `pre-commit` and `commit-msg` hooks, so run those checks before you merge) · Continue: `sleepytoken pin "continue $NIGHT/fix-login"` · Discard: `git -C /work/app worktree remove $NIGHT/fix-login && git -C /work/app branch -D sleepytoken/2026-12-08-fix-login`. If Git reports a dirty worktree, review its changes, move any files you want to keep, and remove only the unwanted files before retrying. After your last fix there, remove only the lines sleepytoken added to its `.git/info/exclude` (`.sleepytoken/` and the `/.aider` ones); leave rules that were there before.

### 2. Menu bar moon (grilled halfway)

- Why: came up twice
- Came from: notes/ideas.md:2
- Folder: `$NIGHT/menu-bar`
- Worked on by: claude, codex (2 runs)

> Window opens.

Keep: it is already in the folder · Continue: `sleepytoken pin "continue $NIGHT/menu-bar"` · Discard: delete `$NIGHT/menu-bar`
"#;

    #[test]
    fn the_pdf_is_written_beside_the_markdown_only_when_asked_for() {
        let root = tempfile::tempdir().unwrap();
        let (tasks, agents) = full_night(root.path());
        write(
            root.path(),
            &tasks,
            &agents,
            at(8, 23, 0),
            at(9, 7, 30),
            false,
        )
        .unwrap();
        assert!(!root.path().join("REPORT.pdf").exists());
        write(
            root.path(),
            &tasks,
            &agents,
            at(8, 23, 0),
            at(9, 7, 30),
            true,
        )
        .unwrap();
        let pdf = std::fs::read(root.path().join("REPORT.pdf")).unwrap();
        assert!(pdf.starts_with(b"%PDF"));
        assert!(!root.path().join(".REPORT.pdf.tmp").exists());
    }

    #[test]
    fn a_pdf_that_cannot_be_written_costs_nothing_else_and_leaves_no_old_one() {
        let root = tempfile::tempdir().unwrap();
        let (tasks, agents) = full_night(root.path());
        let pdf = root.path().join("REPORT.pdf");
        std::fs::write(&pdf, "%PDF of an earlier save").unwrap();
        // A folder where the temporary file goes.
        std::fs::create_dir(root.path().join(".REPORT.pdf.tmp")).unwrap();
        let summary = write(
            root.path(),
            &tasks,
            &agents,
            at(8, 23, 0),
            at(9, 7, 30),
            true,
        );
        assert!(summary.unwrap().starts_with("1 done, "));
        assert!(root.path().join("REPORT.md").is_file());
        assert!(!pdf.exists());
    }

    #[test]
    fn a_limit_that_lifts_on_another_day_names_the_day() {
        let end = Local::now();
        let mut later = agent_state("codex", 2, 1);
        let days = end + chrono::Duration::days(3);
        later.blocked_until = Some(days);
        assert_eq!(
            agent_end_state(&later, end),
            format!("at its limit until {}", days.format("%a %H:%M"))
        );
        let mut soon = agent_state("claude", 2, 1);
        let same_day = end.date_naive().and_hms_opt(23, 59, 0).unwrap();
        let same_day = chrono::TimeZone::from_local_datetime(&Local, &same_day)
            .earliest()
            .unwrap();
        if same_day > end {
            soon.blocked_until = Some(same_day);
            assert_eq!(agent_end_state(&soon, end), "at its limit until 23:59");
        }
    }

    #[test]
    fn retired_at_limit_reports_reset() {
        let now = Local::now();
        let mut agent = agent_state("limited", 1, 1);
        agent.retired = true;
        agent.blocked_until = Some(now + chrono::Duration::days(3));
        assert_eq!(
            agent_end_state(&agent, now),
            format!(
                "at its limit until {}",
                agent.blocked_until.unwrap().format("%a %H:%M")
            )
        );
    }

    #[test]
    fn retired_without_work_reports_budget() {
        let mut agent = agent_state("idle", 1, 0);
        agent.retired = true;
        assert_eq!(agent_end_state(&agent, Local::now()), "had budget left");
    }

    #[test]
    fn counts_of_one_are_singular() {
        let dir = tempfile::tempdir().unwrap();
        let now = Local::now();
        let summary = write(
            dir.path(),
            &[],
            &[agent_state("solo", 1, 1)],
            now,
            now,
            false,
        )
        .unwrap();
        assert!(
            summary.starts_with("0 done, 0 in progress, 1 run, 1 limit hit · "),
            "{summary}"
        );
        let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
        let header = report.lines().nth(2).unwrap();
        assert!(
            header.ends_with(" · 1 agent · 1 run · 1 limit hit · 0 done, 0 in progress"),
            "{header}"
        );

        let two = [agent_state("a", 2, 0), agent_state("b", 1, 2)];
        let summary = write(dir.path(), &[], &two, now, now, false).unwrap();
        assert!(
            summary.starts_with("0 done, 0 in progress, 3 runs, 2 limits hit · "),
            "{summary}"
        );
        let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
        assert!(
            report
                .lines()
                .nth(2)
                .unwrap()
                .contains(" · 2 agents · 3 runs · 2 limits hit · "),
            "{report}"
        );
        let summary = write(dir.path(), &[], &[], now, now, false).unwrap();
        assert!(summary.contains(", 0 runs, 0 limits hit · "), "{summary}");
    }

    #[test]
    fn a_task_that_gave_up_is_counted_in_the_header_and_the_summary() {
        let dir = tempfile::tempdir().unwrap();
        let task_dir = dir.path().join("haiku");
        std::fs::create_dir(&task_dir).unwrap();
        let task = |status, slug: &str| Task {
            slug: slug.into(),
            title: slug.into(),
            kind: "build".into(),
            why: String::new(),
            brief: String::new(),
            repo: None,
            from: vec![],
            dir: task_dir.clone(),
            branch: None,
            status,
            agents: vec!["broken".into()],
            last_agent: None,
            runs: 3,
            stop_runs: 0,
            failures: 3,
            note: String::new(),
            limited_by: vec![],
            from_template: false,
        };
        let now = Local::now();
        let agents = [agent_state("broken", 3, 0)];
        let summary = write(
            dir.path(),
            &[task(Status::Failed, "haiku")],
            &agents,
            now,
            now,
            false,
        )
        .unwrap();
        assert!(
            summary.starts_with("0 done, 0 in progress, 1 gave up, 3 runs, 0 limits hit · "),
            "{summary}"
        );
        let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
        let header = report.lines().nth(2).unwrap();
        assert!(
            header.ends_with(" · 0 done, 0 in progress, 1 gave up"),
            "{header}"
        );
        assert!(report.contains("### 1. haiku (gave up)"), "{report}");

        let two = [task(Status::Failed, "one"), task(Status::Failed, "two")];
        let summary = write(dir.path(), &two, &agents, now, now, false).unwrap();
        assert!(
            summary.starts_with("0 done, 0 in progress, 2 gave up, "),
            "{summary}"
        );

        // A night where nothing gave up reads as before.
        let summary = write(
            dir.path(),
            &[task(Status::Done, "ok")],
            &agents,
            now,
            now,
            false,
        )
        .unwrap();
        assert!(!summary.contains("gave up"), "{summary}");
        let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
        assert!(
            !report.lines().nth(2).unwrap().contains("gave up"),
            "{report}"
        );
    }

    #[test]
    fn minutes_round_the_total_time_across_runs() {
        let dir = tempfile::tempdir().unwrap();
        let now = Local::now();
        let mut slow = agent_state("slow", 0, 0);
        let mut fast = agent_state("fast", 0, 0);
        for _ in 0..2 {
            slow.record_run(chrono::Duration::seconds(50));
            fast.record_run(chrono::Duration::seconds(40));
        }

        write(dir.path(), &[], &[slow, fast], now, now, false).unwrap();
        let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
        assert!(report.contains("| Agent | Runs | Minutes |"), "{report}");
        assert!(report.contains("| slow | 2 | 2 | 0 |"), "{report}");
        assert!(report.contains("| fast | 2 | 1 | 0 |"), "{report}");
    }

    #[test]
    fn report_distinguishes_reserve_from_failure_retirement() {
        let dir = tempfile::tempdir().unwrap();
        let now = Local::now();
        let cases = [
            ("reserved-at-start", 0, 0, "kept its morning reserve"),
            (
                "reserved-after-one-failure",
                1,
                1,
                "kept its morning reserve",
            ),
            (
                "reserved-after-two-failures",
                2,
                2,
                "kept its morning reserve",
            ),
            ("failed", 3, 3, "stopped after failures"),
            ("reserved-by-week", 0, 0, "kept its weekly reserve"),
        ];
        let agents: Vec<_> = cases
            .iter()
            .map(|(name, runs, failures, _)| {
                let mut state = agent_state(name, *runs, 0);
                state.failures_in_row = *failures;
                state.retired = true;
                state.weekly_reserved = *name == "reserved-by-week";
                state.morning_reserved = name.starts_with("reserved") && !state.weekly_reserved;
                state
            })
            .collect();

        write(dir.path(), &[], &agents, now, now, false).unwrap();
        let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
        for (name, runs, _, expected) in cases {
            assert!(
                report.contains(&format!("| {name} | {runs} | 0 | 0 | {expected} |\n")),
                "{report}"
            );
        }
    }

    /// A night with every section: a blocking question, a guess, a fix, a build and two agents.
    fn full_night(root: &Path) -> (Vec<Task>, Vec<AgentState>) {
        let fix = root.join("fix-login");
        let build = root.join("menu-bar");
        std::fs::create_dir_all(fix.join(".sleepytoken")).unwrap();
        std::fs::create_dir_all(&build).unwrap();
        std::fs::write(
            fix.join(".sleepytoken/DONE.md"),
            "# Done\n\nThe loop is fixed.\n",
        )
        .unwrap();
        std::fs::write(
            build.join("GRILL.md"),
            "1. Which stack?\nSwift.\nSource: guess, ask which one you use\n",
        )
        .unwrap();
        std::fs::write(build.join("NOTES.md"), "Window opens.\n").unwrap();
        std::fs::write(
            build.join("QUESTIONS.md"),
            "# Questions for you\n\n## Q1 (blocking): Pay for a developer account?\nContext: signing needs one.\n",
        )
        .unwrap();
        let task = |slug: &str, title: &str, dir: &Path, status| Task {
            slug: slug.into(),
            title: title.into(),
            kind: "build".into(),
            why: "came up twice".into(),
            brief: String::new(),
            repo: None,
            from: vec!["notes/ideas.md:2".into()],
            dir: dir.to_path_buf(),
            branch: None,
            status,
            agents: vec!["claude".into(), "codex".into()],
            last_agent: None,
            runs: 2,
            stop_runs: 0,
            failures: 0,
            note: String::new(),
            limited_by: vec![],
            from_template: false,
        };
        let mut a = task("fix-login", "Fix the login loop", &fix, Status::Done);
        a.branch = Some("sleepytoken/2026-12-08-fix-login".into());
        a.repo = Some("/work/app".into());
        let b = task("menu-bar", "Menu bar moon", &build, Status::Pending);
        let mut claude = agent_state("claude", 3, 1);
        claude.worked = chrono::Duration::minutes(42);
        let codex = agent_state("codex", 1, 0);
        (vec![a, b], vec![claude, codex])
    }

    fn at(day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        chrono::TimeZone::with_ymd_and_hms(&Local, 2026, 12, day, hour, minute, 0).unwrap()
    }

    // The Keep and Discard commands are quoted differently on Windows.
    #[cfg(unix)]
    #[test]
    fn the_whole_markdown_report_reads_as_pinned() {
        let root = tempfile::tempdir().unwrap();
        let (tasks, agents) = full_night(root.path());
        write(
            root.path(),
            &tasks,
            &agents,
            at(8, 23, 0),
            at(9, 7, 30),
            false,
        )
        .unwrap();
        let report = std::fs::read_to_string(root.path().join("REPORT.md"))
            .unwrap()
            .replace(&root.path().display().to_string(), "$NIGHT");
        assert_eq!(report, PINNED, "{report}");
    }

    #[test]
    fn guesses_pair_each_guess_with_its_question() {
        let grill = "# Round 1\n\n1. Who is it for?\nYou, from the March note.\nSource: notes/ideas.md\n\n**Q2. Which language?**\nRust, like your other tools.\n**Source:** guess, ask which stack you want\n\n### 3) How is it priced?\n- Free.\n- Source: none (no note mentions money)\n\n```\nSource: guess inside a fence\n```\n";
        assert_eq!(
            guesses(grill),
            vec![
                (
                    Some("Which language?".into()),
                    "ask which stack you want".into()
                ),
                (
                    Some("How is it priced?".into()),
                    "no note mentions money".into()
                ),
            ]
        );
        assert!(guesses("1. Who?\nSource: TASK.md, the second note\n").is_empty());
        assert_eq!(guesses("Source: guess"), vec![(None, String::new())]);
    }

    #[test]
    fn guess_marks_read_the_way_agents_write_them() {
        let note = |mark: &str| {
            guesses(&format!("1. Which stack?\nRust.\n{mark}\n"))
                .into_iter()
                .map(|(_, n)| n)
                .collect::<Vec<_>>()
        };
        // Dashes, single-star and underscore emphasis are marks, not part of the note.
        assert_eq!(
            note("Source: guess \u{2014} ask which stack"),
            ["ask which stack"]
        );
        assert_eq!(
            note("- **Source**: guess \u{2013} ask which stack"),
            ["ask which stack"]
        );
        assert_eq!(
            note("*Source:* guess, ask which stack"),
            ["ask which stack"]
        );
        assert_eq!(
            note("Source: _guess_ (ask which stack)"),
            ["ask which stack"]
        );
        assert_eq!(
            note("_Source_: *guess*: ask which stack"),
            ["ask which stack"]
        );
        assert_eq!(
            note("Source: Guessed. Ask which stack"),
            ["Ask which stack"]
        );
        // A file whose name starts like the mark is a source, not a guess.
        assert!(note("Source: nonexistent.md").is_empty());
        assert!(note("Source: guesses.md in the repo").is_empty());
        assert!(note("Source: guess/notes.md").is_empty());
        assert!(note("Source: _guess_notes.md_").is_empty());
        // A tab after the colon is whitespace like a space.
        assert_eq!(note("Source:\tguess, ask which stack"), ["ask which stack"]);
        assert_eq!(note("Source: guess,\task which stack"), ["ask which stack"]);
    }

    #[test]
    fn guesses_skip_tilde_fences_too() {
        // A ~~~ block is a code block too, and a ``` inside it does not end it.
        let grill = "1. Which stack?\nRust.\nSource: notes.md\n\n~~~text\nSource: guess, an example\n```\nSource: guess, still the example\n~~~\n\n2. Which name?\nKip.\nSource: guess, ask\n";
        assert_eq!(
            guesses(grill),
            vec![(Some("Which name?".to_string()), "ask".to_string())]
        );
    }

    #[test]
    fn question_numbers_with_dashes_and_notes_after_the_mark() {
        for (line, want) in [
            ("### Q1 \u{2014} Who is it for?", "Who is it for?"),
            ("**Q2 \u{2013} Which language?**", "Which language?"),
            ("#### 5 - Who pays?", "Who pays?"),
            ("4/ Who pays?", "Who pays?"),
            ("1. Which stack? (scope)", "Which stack?"),
            ("**1. Which stack?** (decides the rest)", "Which stack?"),
        ] {
            assert_eq!(question_text(line).as_deref(), Some(want), "{line}");
        }
        // Digits that are part of the question stay.
        for line in [
            "2FA or passwords?",
            "3D or 2D?",
            "5 seats or 10?",
            "1.5 hours or 2?",
            "24/7 support?",
            "2-way sync?",
        ] {
            assert_eq!(question_text(line).as_deref(), Some(line));
            // `1)` and `Q1:` are numbers of the list even without a space after them.
            for number in ["1. ", "1)", "Q1:"] {
                let numbered = format!("### {number}{line}");
                assert_eq!(
                    question_text(&numbered).as_deref(),
                    Some(line),
                    "{numbered}"
                );
            }
        }
        // The guess belongs to the question it follows, not the one before it.
        let grill = "1. Who is it for?\nYou.\nSource: notes.md\n\n**2. Which stack?** (decides the rest)\nRust.\nSource: guess, ask\n";
        assert_eq!(guesses(grill)[0].0.as_deref(), Some("Which stack?"));
        // An answer is still not a question.
        assert_eq!(
            question_text("Rust, like your other tools (see notes)."),
            None
        );
        // The note is the whole closing bracket; a `?` inside it does not start it.
        assert_eq!(
            question_text("1. Which stack? (Rust or Go? (choose one))").as_deref(),
            Some("Which stack?")
        );
        assert_eq!(question_text("Probably Rust (or Go? (unsure))"), None);
        // A source line that ends in a question is still the guess of the question above.
        let grill = "1. Which stack?\nRust.\nSource: guess, which stack? (ask the user)\n";
        let found = guesses(grill);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0.as_deref(), Some("Which stack?"));
    }

    #[test]
    fn a_night_with_no_tasks_says_so_under_work() {
        let dir = tempfile::tempdir().unwrap();
        let now = Local::now();
        write(
            dir.path(),
            &[],
            &[agent_state("solo", 0, 0)],
            now,
            now,
            false,
        )
        .unwrap();
        let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
        assert!(
            report.ends_with(
                "\n## Work\n\nNothing was picked tonight. Pin something with `sleepytoken pin \"...\"` or add ideas to your notes.\n"
            ),
            "{report}"
        );
    }

    #[test]
    fn report_falls_back_to_notes_when_done_is_blank() {
        let padded_done = format!("{}Finished.\n", " \t\n".repeat(20));
        for (done, notes, expected_excerpt) in [
            ("", "Notes from the run.\n", Some("> Notes from the run.")),
            (
                " \t\n\n",
                "Notes from the run.\n",
                Some("> Notes from the run."),
            ),
            (" \t\n", "\n   \n", None),
            ("Finished.\n", "Notes from the run.\n", Some("> Finished.")),
            (
                padded_done.as_str(),
                "Notes from the run.\n",
                Some("> Finished."),
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let task_dir = dir.path().join("sample-task");
            std::fs::create_dir(&task_dir).unwrap();
            std::fs::write(task_dir.join("DONE.md"), done).unwrap();
            std::fs::write(task_dir.join("NOTES.md"), notes).unwrap();
            let task = Task {
                slug: "sample-task".into(),
                title: "Sample task".into(),
                kind: "build".into(),
                why: String::new(),
                brief: String::new(),
                repo: None,
                from: vec![],
                dir: task_dir,
                branch: None,
                status: Status::Done,
                agents: vec!["solo".into()],
                last_agent: None,
                runs: 1,
                stop_runs: 0,
                failures: 0,
                note: String::new(),
                limited_by: vec![],
                from_template: false,
            };
            let now = Local::now();
            write(
                dir.path(),
                &[task],
                &[agent_state("solo", 1, 0)],
                now,
                now,
                false,
            )
            .unwrap();
            let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
            let (attribution, excerpt) =
                report.split_once("- Worked on by: solo (1 run)\n").unwrap();
            assert!(attribution.contains("## Work"), "{report}");
            let block = excerpt.lines().find(|line| line.starts_with("> "));
            assert_eq!(block, expected_excerpt, "{report}");
        }
    }

    #[test]
    fn report_lists_guessed_answers_first() {
        let dir = tempfile::tempdir().unwrap();
        let task_dir = dir.path().join("grok-adapter");
        std::fs::create_dir(&task_dir).unwrap();
        std::fs::write(
            task_dir.join("GRILL.md"),
            "1. Which models?\nGrok 4.\nSource: guess, check which model you pay for\n",
        )
        .unwrap();
        let task = Task {
            slug: "grok-adapter".into(),
            title: "Grok adapter".into(),
            kind: "build".into(),
            why: String::new(),
            brief: String::new(),
            repo: None,
            from: vec![],
            dir: task_dir,
            branch: None,
            status: Status::Done,
            agents: vec!["codex".into()],
            last_agent: None,
            runs: 1,
            stop_runs: 0,
            failures: 0,
            note: String::new(),
            limited_by: vec![],
            from_template: false,
        };
        let now = Local::now();
        let summary = write(
            dir.path(),
            &[task],
            &[agent_state("codex", 1, 0)],
            now,
            now,
            false,
        )
        .unwrap();
        assert!(
            summary.starts_with("1 done, 0 in progress, 1 run, 0 limits hit, 1 guess to check · "),
            "{summary}"
        );
        let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
        let guessed = report.find("## Guessed answers").expect(&report);
        assert!(guessed < report.find("## Agents").unwrap(), "{report}");
        assert!(
            report.contains("- Which models? Would settle it: check which model you pay for\n"),
            "{report}"
        );
        assert!(report.contains("backed this answer"), "{report}");
        assert!(
            report.contains("- Worked on by: codex (1 run)\n"),
            "{report}"
        );
    }

    #[test]
    fn keep_line_for_a_fix_branch_says_checkpoints_skipped_hooks() {
        let dir = tempfile::tempdir().unwrap();
        let task_dir = dir.path().join("fix-login");
        std::fs::create_dir(&task_dir).unwrap();
        let task = Task {
            slug: "fix-login".into(),
            title: "Fix login".into(),
            kind: "fix".into(),
            why: String::new(),
            brief: String::new(),
            repo: Some(dir.path().join("app")),
            from: vec![],
            dir: task_dir,
            branch: Some("sleepytoken/2026-12-16-fix-login".into()),
            status: Status::Done,
            agents: vec!["codex".into()],
            last_agent: None,
            runs: 1,
            stop_runs: 0,
            failures: 0,
            note: String::new(),
            limited_by: vec![],
            from_template: false,
        };
        let now = Local::now();
        write(
            dir.path(),
            &[task],
            &[agent_state("codex", 1, 0)],
            now,
            now,
            false,
        )
        .unwrap();
        let report = std::fs::read_to_string(dir.path().join("REPORT.md")).unwrap();
        let keep = report
            .lines()
            .find(|l| l.starts_with("Keep: "))
            .expect(&report);
        assert!(
            keep.contains("skipped your `pre-commit` and `commit-msg` hooks, so run those checks before you merge"),
            "{keep}"
        );
    }

    #[test]
    fn continue_line_for_a_fix_in_a_folder_with_a_space_has_no_single_quotes() {
        let dir = tempfile::tempdir().unwrap();
        let night = dir.path().join("My Nights");
        let task_dir = night.join("fix-login");
        std::fs::create_dir_all(&task_dir).unwrap();
        let task = Task {
            slug: "fix-login".into(),
            title: "Fix login".into(),
            kind: "fix".into(),
            why: String::new(),
            brief: String::new(),
            repo: Some(dir.path().join("app")),
            from: vec![],
            dir: task_dir.clone(),
            branch: Some("sleepytoken/2026-12-16-fix-login".into()),
            status: Status::Done,
            agents: vec!["codex".into()],
            last_agent: None,
            runs: 1,
            stop_runs: 0,
            failures: 0,
            note: String::new(),
            limited_by: vec![],
            from_template: false,
        };
        let now = Local::now();
        write(
            &night,
            &[task],
            &[agent_state("codex", 1, 0)],
            now,
            now,
            false,
        )
        .unwrap();
        let report = std::fs::read_to_string(night.join("REPORT.md")).unwrap();
        let keep = report
            .lines()
            .find(|l| l.starts_with("Keep: "))
            .expect(&report);
        let expected = format!(
            "Continue: `sleepytoken pin \"continue {}\"`",
            util::tilde(&task_dir)
        );
        assert!(keep.contains(&expected), "{keep}");
        // Discard is not in double quotes and stays quoted for the shell.
        assert!(
            keep.contains(&format!("worktree remove {}", util::shell_path(&task_dir))),
            "{keep}"
        );
    }

    #[test]
    fn valid_notify_url_requires_http_scheme() {
        assert_eq!(
            valid_notify_url("https://ntfy.sh/sleepytoken"),
            Some("https://ntfy.sh/sleepytoken")
        );
        assert_eq!(
            valid_notify_url(" http://127.0.0.1:8080/hook "),
            Some("http://127.0.0.1:8080/hook")
        );
        assert_eq!(valid_notify_url("file:///etc/passwd"), None);
        assert_eq!(valid_notify_url(""), None);
    }

    #[test]
    fn notify_url_posts_summary_to_http_endpoint() {
        if util::which("curl").is_none() {
            return;
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        let url = format!("http://{addr}/sleepytoken");
        assert!(notify("2 done, 0 in progress", Some(&url)));
        let req = handle.join().unwrap();
        assert!(req.contains("Title: sleepytoken"), "{req}");
        assert!(req.contains("2 done, 0 in progress"), "{req}");
    }

    #[test]
    fn notify_url_returns_false_when_post_fails_or_gets_404() {
        if util::which("curl").is_none() {
            return;
        }
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_addr = closed.local_addr().unwrap();
        drop(closed);
        assert!(!notify(
            "2 done, 0 in progress",
            Some(&format!("http://{closed_addr}/sleepytoken"))
        ));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let _ =
                stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nnot found");
        });
        let url = format!("http://{addr}/missing");
        assert!(!notify("2 done, 0 in progress", Some(&url)));
        handle.join().unwrap();
    }

    #[test]
    fn guesses_keep_trailing_parens_and_respect_fence_width() {
        let grill = concat!(
            "1. Which stack?\n",
            "Rust.\n",
            "Source: guess, ask which stack (Rust or Go)\n",
            "\n",
            "````markdown\n",
            "```\n",
            "Source: guess, example inside outer fence\n",
            "```\n",
            "````\n",
            "\n",
            "```inline``` text\n",
            "2. Which DB?\n",
            "SQLite.\n",
            "Source: guess (confirm SQLite vs Postgres)\n",
        );
        assert_eq!(
            guesses(grill),
            vec![
                (
                    Some("Which stack?".into()),
                    "ask which stack (Rust or Go)".into()
                ),
                (
                    Some("Which DB?".into()),
                    "confirm SQLite vs Postgres".into()
                ),
            ]
        );
    }
}
