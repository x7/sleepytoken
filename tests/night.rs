mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

const PICKS: &str = r#"[{"title":"Night demo one","kind":"build","why":"came up twice","brief":"make hello.txt","candidates":[1]},{"title":"Night demo two","kind":"research","why":"came up once","brief":"write a report","candidates":[2]}]"#;

fn script(dir: &Path, name: &str, build: &str) -> PathBuf {
    let path = dir.join(format!("{name}.sh"));
    let body = format!(
        r#"#!/bin/sh
p="$1"
case "$p" in
  *"choosing work"*) echo "Sure, here is tonight's plan:"; echo '{PICKS}' ;;
  *"grill this idea"*) sleep 1; printf '# Grill\n\n1. What? Answer.\n' > GRILL.md; printf '# Spec\n\nhello.txt\n' > SPEC.md; echo grilled ;;
  *) {build} ;;
esac
"#
    );
    std::fs::write(&path, body).unwrap();
    path
}

fn toml_str(path: &Path) -> String {
    serde_json::to_string(&path.to_string_lossy()).unwrap()
}

fn agent_cmd(script: &Path) -> String {
    if cfg!(windows) {
        format!(r#"["cmd", "/C", {}, "{{prompt}}"]"#, toml_str(script))
    } else {
        format!(r#"["sh", {}, "{{prompt}}"]"#, toml_str(script))
    }
}

fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().to_path_buf();
    let notes = root.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(
        notes.join("ideas.md"),
        "# Ideas\n- [ ] Make a tiny hello file generator for the demo\n- [ ] Research how agents report usage limits\nIdea: a menu bar moon that shows tokens left\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("norepos")).unwrap();
    let sleepy = script(
        &root,
        "sleepy",
        r#"echo "started by sleepy" > NOTES.md; echo "You've hit your limit · try again in 2 seconds"; exit 1"#,
    );
    let steady = script(
        &root,
        "steady",
        r#"sleep 1; echo hello > hello.txt; printf '# Done\n\nmade hello.txt\n' > DONE.md; echo finished"#,
    );
    let config = root.join("config.toml");
    std::fs::write(
        &config,
        format!(
            r#"first_pick = 2
max_tasks = 2
[sources]
only = ["markdown"]
markdown = [{notes}]
repos = [{norepos}]
[agents.sleepy]
command = {sleepy}
[agents.steady]
command = {steady}
"#,
            notes = toml_str(&notes),
            norepos = toml_str(&root.join("norepos")),
            sleepy = agent_cmd(&sleepy),
            steady = agent_cmd(&steady),
        ),
    )
    .unwrap();
    (tmp, root, config)
}

fn sleepytoken(root: &Path, config: &Path) -> Command {
    let mut cmd = common::sleepytoken(root);
    cmd.env("SLEEPYTOKEN_HOME", root.join("state"))
        .env("SLEEPYTOKEN_NO_NOTIFY", "1")
        .env("NO_COLOR", "1")
        .arg("--config")
        .arg(config);
    cmd
}

#[test]
fn ideas_come_from_notes() {
    let (_tmp, root, config) = setup();
    let out = sleepytoken(&root, &config)
        .args(["ideas", "--json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ideas: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let texts: Vec<String> = ideas
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["text"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(texts.len(), 3, "{texts:?}");
    assert!(texts.iter().any(|t| t.contains("menu bar moon")));
}

#[cfg(unix)]
#[test]
fn a_run_prompt_also_pinned_runs_once() {
    let (_tmp, root, config) = setup();
    std::fs::write(root.join("notes/ideas.md"), "").unwrap();
    let out_dir = root.join("nights");
    let prompt = "write a haiku about tokens";
    let pin = sleepytoken(&root, &config)
        .args(["pin", prompt])
        .output()
        .unwrap();
    assert!(pin.status.success());

    let out = sleepytoken(&root, &config)
        .args([
            "run",
            &format!(" {prompt} "),
            "--for",
            "3m",
            "--agents",
            "steady",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tasks: serde_json::Value =
        serde_json::from_slice(&std::fs::read(night.join("tasks.json")).unwrap()).unwrap();
    let tasks = tasks.as_array().unwrap();
    assert_eq!(tasks.len(), 1, "{stdout}");
    assert_eq!(tasks[0]["status"], "done", "{stdout}");
    let report = std::fs::read_to_string(night.join("REPORT.md")).unwrap();
    assert!(!report.contains("morning reserve"), "{report}");
    assert!(report.contains("had budget left"), "{report}");
    assert_eq!(
        std::fs::read_to_string(root.join("state/queue.md")).unwrap(),
        ""
    );
}

#[cfg(unix)]
#[test]
fn a_night_keeps_pins_past_max_tasks() {
    let (_tmp, root, config) = setup();
    std::fs::write(root.join("notes/ideas.md"), "").unwrap();
    let out_dir = root.join("nights");
    let pins = [
        "write a haiku about tokens",
        "write a limerick about naps",
        "write a sonnet about cron",
    ];
    for pin_text in pins {
        let pin = sleepytoken(&root, &config)
            .args(["pin", pin_text])
            .output()
            .unwrap();
        assert!(pin.status.success());
    }

    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--for",
            "3m",
            "--agents",
            "steady",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tasks: serde_json::Value =
        serde_json::from_slice(&std::fs::read(night.join("tasks.json")).unwrap()).unwrap();
    let tasks = tasks.as_array().unwrap();
    assert_eq!(tasks.len(), 1, "{stdout}");
    assert_eq!(tasks[0]["status"], "done", "{stdout}");
    let task = tasks[0].to_string();
    assert!(
        task.contains("haiku about tokens"),
        "expected the haiku pin in task: {task}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("state/queue.md")).unwrap(),
        "- write a limerick about naps\n- write a sonnet about cron\n"
    );
}

#[cfg(unix)]
#[test]
fn a_pin_queued_twice_runs_once_under_max_tasks_and_one_copy_waits() {
    let (_tmp, root, config) = setup();
    std::fs::write(root.join("notes/ideas.md"), "").unwrap();
    std::fs::create_dir_all(root.join("state")).unwrap();
    std::fs::write(
        root.join("state/queue.md"),
        "- write a haiku about tokens\n- write a haiku about tokens\n",
    )
    .unwrap();
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--for",
            "3m",
            "--agents",
            "steady",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tasks: serde_json::Value =
        serde_json::from_slice(&std::fs::read(night.join("tasks.json")).unwrap()).unwrap();
    assert_eq!(tasks.as_array().unwrap().len(), 1, "{stdout}");
    assert_eq!(
        std::fs::read_to_string(root.join("state/queue.md")).unwrap(),
        "- write a haiku about tokens\n"
    );
}

#[cfg(unix)]
#[test]
fn a_night_hands_work_over_when_an_agent_hits_its_limit() {
    let (_tmp, root, config) = setup();
    let out_dir = root.join("nights");
    let pin = sleepytoken(&root, &config)
        .args(["pin", "write", "a", "haiku", "about", "tokens"])
        .output()
        .unwrap();
    assert!(pin.status.success());
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--for",
            "3m",
            "--agents",
            "sleepy,steady",
            "--max-tasks",
            "3",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tasks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(night.join("tasks.json")).unwrap()).unwrap();
    let tasks = tasks.as_array().unwrap();
    assert_eq!(tasks.len(), 3, "{stdout}");
    assert_eq!(tasks[0]["title"], "write a haiku about tokens");
    for t in tasks {
        assert_eq!(t["status"], "done", "{stdout}");
        let dir = PathBuf::from(t["dir"].as_str().unwrap());
        for f in ["TASK.md", "GRILL.md", "SPEC.md", "DONE.md"] {
            assert!(dir.join(f).is_file(), "{} lacks {f}", dir.display());
        }
    }
    let stopped_notes = tasks.iter().any(|t| {
        let dir = PathBuf::from(t["dir"].as_str().unwrap());
        std::fs::read_to_string(dir.join("NOTES.md"))
            .unwrap_or_default()
            .contains("sleepy stopped: it hit its usage limit")
    });
    assert!(stopped_notes, "no task notes say where sleepy stopped");
    let first = PathBuf::from(tasks[0]["dir"].as_str().unwrap());
    let commits = Command::new("git")
        .arg("-C")
        .arg(&first)
        .args(["log", "--format=%s"])
        .output()
        .unwrap();
    let commits = String::from_utf8_lossy(&commits.stdout);
    assert!(commits.contains("sleepytoken: "), "{commits}");
    let task_md = std::fs::read_to_string(night.join("night-demo-one/TASK.md")).unwrap();
    assert!(task_md.contains("tiny hello file generator"), "{task_md}");

    let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
    assert!(
        events.contains(r#""kind":"limit","agent":"sleepy""#),
        "{events}"
    );
    assert!(
        events.contains(r#""kind":"handoff","agent":"steady""#),
        "{events}"
    );
    assert!(
        events.contains(r#""kind":"back","agent":"sleepy""#),
        "{events}"
    );
    let report = std::fs::read_to_string(night.join("REPORT.md")).unwrap();
    assert!(report.contains("3 done"), "{report}");
    assert!(report.contains("| sleepy |"), "{report}");
    assert!(stdout.contains("good morning"), "{stdout}");
    assert_eq!(
        std::fs::read_to_string(root.join("state/queue.md")).unwrap(),
        ""
    );

    let replay = sleepytoken(&root, &config)
        .args(["replay", "--seconds", "1"])
        .arg(&night)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&replay.stdout).contains("hit its limit"));
}

#[cfg(unix)]
#[test]
fn a_finished_idea_is_ticked_only_when_the_config_asks_for_it() {
    for on in [false, true] {
        let (_tmp, root, config) = setup();
        if on {
            let text = std::fs::read_to_string(&config).unwrap();
            let text = text.replace("[sources]\n", "[sources]\ntick_done = true\n");
            std::fs::write(&config, text).unwrap();
        }
        let notes = root.join("notes/ideas.md");
        let before = std::fs::read_to_string(&notes).unwrap();
        let saved = std::fs::metadata(&notes).unwrap().modified().unwrap();
        let out = sleepytoken(&root, &config)
            .args([
                "run",
                "--for",
                "3m",
                "--agents",
                "steady",
                "--max-tasks",
                "1",
                "--out",
            ])
            .arg(root.join("nights"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(stdout.contains("1 done"), "{stdout}");
        let after = std::fs::read_to_string(&notes).unwrap();
        if on {
            assert_eq!(after, before.replace("[ ] Make a tiny", "[x] Make a tiny"));
            let line = "▸ ticked 1 box in ~/notes/ideas.md";
            assert!(stdout.contains(line), "{stdout}");
        } else {
            assert_eq!(after, before);
            let modified = std::fs::metadata(&notes).unwrap().modified().unwrap();
            assert_eq!(modified, saved);
            assert!(!stdout.contains("ticked"), "{stdout}");
        }
    }
}

#[cfg(unix)]
#[test]
fn an_offline_agent_gives_its_task_back_and_counts_no_failure() {
    let (_tmp, root, config) = setup();
    let offline = root.join("offline.sh");
    std::fs::write(
        &offline,
        "#!/bin/sh\necho 'API Error: Connection dropped (ECONNRESET)'\nexit 1\n",
    )
    .unwrap();
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            "{text}[agents.offline]\ncommand = {}\n",
            agent_cmd(&offline)
        ),
    )
    .unwrap();
    let pin = sleepytoken(&root, &config)
        .args(["pin", "write a haiku about tokens"])
        .output()
        .unwrap();
    assert!(pin.status.success());
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "tiny offline test",
            "--for",
            "3m",
            "--agents",
            "offline,steady",
            "--max-tasks",
            "2",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tasks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(night.join("tasks.json")).unwrap()).unwrap();
    let tasks = tasks.as_array().unwrap();
    assert_eq!(tasks.len(), 2, "{stdout}");
    for t in tasks {
        assert_eq!(t["status"], "done", "{stdout}");
        assert_eq!(t["failures"], 0, "{stdout}");
    }
    let offline_runs: u64 = tasks.iter().map(|t| t["stop_runs"].as_u64().unwrap()).sum();
    assert_eq!(offline_runs, 1, "{stdout}");
    let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
    assert!(events.contains("offline · retrying at "), "{events}");
    assert!(!events.contains(r#""kind":"fail""#), "{events}");
    assert!(!events.contains(r#""kind":"retire""#), "{events}");
    let report = std::fs::read_to_string(night.join("REPORT.md")).unwrap();
    assert!(report.contains("could not reach the network"), "{report}");
}

#[cfg(unix)]
#[test]
fn a_pick_without_a_network_holds_the_agent_back() {
    let (_tmp, root, config) = setup();
    let ideas: String = (1..=30)
        .map(|n| format!("- [ ] Build tool number {n} that counts the words in a folder\n"))
        .collect();
    std::fs::write(root.join("notes/ideas.md"), format!("# Ideas\n{ideas}")).unwrap();
    let patchy = root.join("patchy.sh");
    std::fs::write(
        &patchy,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n  *\"choosing work\"*) echo \"$1\"; echo 'API Error: Connection dropped (ECONNRESET)'; exit 1 ;;\nesac\nexec sh '{}' \"$1\"\n",
            root.join("steady.sh").display()
        ),
    )
    .unwrap();
    let text = std::fs::read_to_string(&config)
        .unwrap()
        .replace("first_pick = 2", "first_pick = 1");
    std::fs::write(
        &config,
        format!("{text}[agents.patchy]\ncommand = {}\n", agent_cmd(&patchy)),
    )
    .unwrap();
    for (args, done) in [(&["run"][..], 0), (&["run", "tiny pick test"][..], 1)] {
        let out_dir = root.join(format!("nights-{done}"));
        let out = sleepytoken(&root, &config)
            .args(args)
            .args(["--for", "1m", "--agents", "patchy", "--out"])
            .arg(&out_dir)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let night = std::fs::read_dir(&out_dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
        assert!(events.contains("offline · retrying at "), "{events}");
        assert!(events.contains("after your wake time"), "{events}");
        assert_eq!(events.matches(r#""kind":"done""#).count(), done, "{events}");
    }
}

#[cfg(unix)]
#[test]
fn aider_without_a_model_or_a_key_is_never_started() {
    let (_tmp, root, config) = setup();
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let started = root.join("aider-started");
    write_stop_script(
        &bin.join("aider"),
        &format!(
            "#!/bin/sh\ntouch '{}'\nfor last; do :; done\nexec sh '{}' \"$last\"\n",
            started.display(),
            root.join("steady.sh").display()
        ),
    );
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let missing = "no model or API key · set a key like OPENAI_API_KEY";
    let night = |agents: &str, out: &str| {
        let mut cmd = sleepytoken(&root, &config);
        cmd.env("PATH", &path)
            .args(["run", "tiny aider test", "--for", "1m", "--max-tasks", "1"])
            .args(["--agents", agents, "--out"])
            .arg(root.join(out));
        cmd
    };

    let alone = night("aider", "alone").output().unwrap();
    let stderr = String::from_utf8_lossy(&alone.stderr);
    assert!(!alone.status.success(), "{stderr}");
    assert!(
        stderr.contains(&format!("no agent is ready to work (aider: {missing}")),
        "{stderr}"
    );
    assert!(!root.join("alone").exists());

    let both = night("aider,steady", "both").output().unwrap();
    let stdout = String::from_utf8_lossy(&both.stdout);
    assert!(both.status.success(), "{stdout}");
    assert!(stdout.contains(&format!("aider    {missing}")), "{stdout}");
    assert!(stdout.contains("1 done"), "{stdout}");
    let folder = std::fs::read_dir(root.join("both"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let report = std::fs::read_to_string(folder.join("REPORT.md")).unwrap();
    assert!(report.contains(missing), "{report}");

    let status = |args: &[&str]| {
        let out = sleepytoken(&root, &config)
            .env("PATH", &bin)
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let text = status(&["status"]);
    assert!(text.contains(&format!("aider    {missing}")), "{text}");
    let json: serde_json::Value = serde_json::from_str(&status(&["status", "--json"])).unwrap();
    let aider = json["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["name"] == "aider")
        .unwrap();
    assert!(aider["note"].as_str().unwrap().contains(missing), "{aider}");
    assert!(
        !started.exists(),
        "aider was started without a model or key"
    );

    let ready = night("aider", "ready")
        .env("OPENAI_API_KEY", "test")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&ready.stdout);
    assert!(stdout.contains("1 done"), "{stdout}");
    assert!(started.exists(), "{stdout}");
}

#[cfg(unix)]
#[test]
fn an_empty_night_has_a_readable_report() {
    let (_tmp, root, config) = setup();
    std::fs::remove_file(root.join("notes/ideas.md")).unwrap();
    let out_dir = root.join("nights");
    let original = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("out = {}\n{original}", toml_str(&out_dir))).unwrap();

    let out = sleepytoken(&root, &config)
        .args(["run", "--for", "3m", "--agents", "steady"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("nothing to work on tonight"), "{stdout}");
    assert!(!stdout.contains("good morning"), "{stdout}");

    let replay = sleepytoken(&root, &config)
        .args(["replay", "--seconds", "1"])
        .output()
        .unwrap();
    let replayed = String::from_utf8_lossy(&replay.stdout);
    assert!(
        replayed.contains("☾ nothing to work on tonight"),
        "{replayed}"
    );
    assert!(!replayed.contains("good morning"), "{replayed}");

    let report = sleepytoken(&root, &config).arg("report").output().unwrap();
    let text = String::from_utf8_lossy(&report.stdout);
    assert!(
        report.status.success(),
        "{text}\n{}",
        String::from_utf8_lossy(&report.stderr)
    );
    assert!(text.contains("0 runs"), "{text}");
    assert!(text.contains("0 limits hit"), "{text}");
    assert!(text.contains("0 done, 0 in progress"), "{text}");
    assert!(text.contains("| steady | 0 | 0 | 0 |"), "{text}");
    assert!(
        text.contains("## Work\n\nNothing was picked tonight. Pin something with `sleepytoken pin"),
        "{text}"
    );
}

#[test]
fn dry_run_starts_no_agent() {
    let (_tmp, root, config) = setup();
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--dry-run",
            "--for",
            "1h",
            "--agents",
            "sleepy",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(stdout.contains("dry run"), "{stdout}");
    assert!(!root.join("notes/GRILL.md").exists());
    assert!(!out_dir.exists());
}

#[test]
fn dry_run_with_no_ideas_prints_empty_notice() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let notes = root.join("notes");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::create_dir_all(root.join("repos")).unwrap();
    let config = root.join("config.toml");
    let script = root.join("fake.sh");
    std::fs::write(&script, "#!/bin/sh\n").unwrap();
    std::fs::write(
        &config,
        format!(
            "[sources]\nonly = [\"markdown\"]\nmarkdown = [{notes}]\nrepos = [{repos}]\n[agents.sleepy]\ncommand = {cmd}\n",
            notes = toml_str(&notes),
            repos = toml_str(&root.join("repos")),
            cmd = agent_cmd(&script),
        ),
    )
    .unwrap();
    let out = sleepytoken(root, &config)
        .args(["run", "--dry-run", "--for", "1h", "--agents", "sleepy"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains("No ideas found (dry run, no agent was started)."),
        "{stdout}"
    );
    assert!(!stdout.contains("Top ideas tonight"), "{stdout}");
}

#[test]
fn dry_run_lists_the_prompt_and_pins_and_keeps_the_queue() {
    let (_tmp, root, config) = setup();
    let out_dir = root.join("nights");
    let pin = sleepytoken(&root, &config)
        .args(["pin", "write a haiku about tokens"])
        .output()
        .unwrap();
    assert!(pin.status.success());
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "add a dark mode toggle",
            "--dry-run",
            "--for",
            "1h",
            "--agents",
            "sleepy",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    let first = stdout
        .find("Runs first (your prompt and pins):")
        .expect(&stdout);
    let prompt = stdout.find("add a dark mode toggle").expect(&stdout);
    let pinned = stdout.find("write a haiku about tokens").expect(&stdout);
    let ideas = stdout.find("Top ideas tonight").expect(&stdout);
    assert!(
        first < prompt && prompt < pinned && pinned < ideas,
        "{stdout}"
    );
    let status = sleepytoken(&root, &config)
        .arg("status")
        .env("PATH", &root)
        .output()
        .unwrap();
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(status.contains("1 pinned for tonight"), "{status}");
    assert!(!out_dir.exists());
}

#[test]
fn zero_max_tasks_fails_before_anything_starts() {
    let (_tmp, root, config) = setup();
    let out_dir = root.join("nights");
    for extra in [
        &["--max-tasks", "0"][..],
        &["--max-tasks", "0", "--dry-run"][..],
    ] {
        let out = sleepytoken(&root, &config)
            .args(["run", "--for", "1h", "--agents", "steady", "--out"])
            .arg(&out_dir)
            .args(extra)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{extra:?}: {stderr}");
        assert!(
            stderr.contains("max_tasks must be at least 1"),
            "{extra:?}: {stderr}"
        );
        assert!(!out_dir.exists(), "{extra:?}: made a night folder");
    }
    // the same from the config file
    let zero = std::fs::read_to_string(&config)
        .unwrap()
        .replace("max_tasks = 2", "max_tasks = 0");
    std::fs::write(&config, zero).unwrap();
    let out = sleepytoken(&root, &config)
        .args(["run", "--for", "1h", "--agents", "steady", "--out"])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("max_tasks must be at least 1"), "{stderr}");
    assert!(!out_dir.exists());
}

#[test]
fn dry_run_leaves_an_existing_dated_folder_untouched() {
    let (_tmp, root, config) = setup();
    let out_dir = root.join("nights");
    let dated = out_dir.join(chrono::Local::now().format("%Y-%m-%d").to_string());
    std::fs::create_dir_all(&dated).unwrap();
    let note = dated.join("notes.txt");
    std::fs::write(&note, "keep me").unwrap();

    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--dry-run",
            "--for",
            "1h",
            "--agents",
            "sleepy",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read_to_string(note).unwrap(), "keep me");
    assert!(!dated.join("events.jsonl").exists());
    assert_eq!(std::fs::read_dir(out_dir).unwrap().count(), 1);
}

#[test]
fn reserve_percent_stops_agent_with_usage_reading_and_ignores_others() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let notes = root.join("notes");
    let sessions = root.join("codex-sessions");
    let out_dir = root.join("nights");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::create_dir_all(root.join("norepos")).unwrap();
    std::fs::write(
        notes.join("ideas.md"),
        "# Ideas\n- [ ] Build a tiny hello file generator for reserve testing\n",
    )
    .unwrap();
    let future = chrono::Local::now().timestamp() + 3600;
    std::fs::write(
        sessions.join("rollout.jsonl"),
        format!(
            "{{\"rate_limits\":{{\"primary\":{{\"used_percent\":85.0,\"resets_at\":{future}}}}}}}\n"
        ),
    )
    .unwrap();
    let marker = root.join("codex-ran");
    let codex_script = root.join("fake-codex.sh");
    std::fs::write(
        &codex_script,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .unwrap();
    let config = root.join("config.toml");
    std::fs::write(
        &config,
        format!(
            r#"[sources]
only = ["markdown"]
markdown = [{notes}]
repos = [{norepos}]
[agents.codex]
command = {cmd}
sessions = [{sessions}]
reserve_percent = 20
"#,
            notes = toml_str(&notes),
            norepos = toml_str(&root.join("norepos")),
            cmd = agent_cmd(&codex_script),
            sessions = toml_str(&sessions),
        ),
    )
    .unwrap();
    let out = sleepytoken(root, &config)
        .args([
            "run",
            "tiny reserve test",
            "--for",
            "1m",
            "--agents",
            "codex",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !marker.exists(),
        "codex should not have run when at 15% left with reserve_percent = 20"
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
    assert!(events.contains("reserve 20%"), "{events}");
    let report = std::fs::read_to_string(night.join("REPORT.md")).unwrap();
    assert!(report.contains("kept its morning reserve"), "{report}");
}

#[cfg(unix)]
#[test]
fn weekly_reserve_reached_during_a_run_stops_before_the_next_one() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let notes = root.join("notes");
    let sessions = root.join("codex-sessions");
    let out_dir = root.join("nights");
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::create_dir_all(root.join("norepos")).unwrap();
    let future = chrono::Local::now().timestamp() + 3600;
    let limits = |week_used: u32| {
        format!(
            r#"{{"rate_limits":{{"primary":{{"used_percent":5,"resets_at":{future}}},"secondary":{{"used_percent":{week_used},"resets_at":{future}}}}}}}"#
        )
    };
    let rollout = sessions.join("rollout.jsonl");
    std::fs::write(&rollout, limits(50)).unwrap();
    let runs = root.join("codex-runs");
    let codex_script = root.join("fake-codex.sh");
    std::fs::write(
        &codex_script,
        format!(
            "#!/bin/sh\necho run >> '{}'\necho '{}' > '{}'\n",
            runs.display(),
            limits(90),
            rollout.display()
        ),
    )
    .unwrap();
    let config = root.join("config.toml");
    std::fs::write(
        &config,
        format!(
            r#"[sources]
only = ["markdown"]
markdown = [{notes}]
repos = [{norepos}]
[agents.codex]
command = {cmd}
sessions = [{sessions}]
weekly_reserve_percent = 20
"#,
            notes = toml_str(&notes),
            norepos = toml_str(&root.join("norepos")),
            cmd = agent_cmd(&codex_script),
            sessions = toml_str(&sessions),
        ),
    )
    .unwrap();
    let out = sleepytoken(root, &config)
        .args([
            "run",
            "tiny weekly reserve test",
            "--for",
            "1m",
            "--agents",
            "codex",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read_to_string(&runs).unwrap(), "run\n", "{stdout}");
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
    assert!(
        events.contains("at 10% of the week left (weekly reserve 20%)"),
        "{events}"
    );
    let report = std::fs::read_to_string(night.join("REPORT.md")).unwrap();
    assert!(report.contains("kept its weekly reserve"), "{report}");
}

#[test]
fn start_line_omits_reserve_when_no_agent_supports_it() {
    let (_tmp, root, config) = setup();
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--dry-run",
            "--for",
            "3m",
            "--reserve",
            "20",
            "--agents",
            "sleepy",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let start_line = stdout
        .lines()
        .find(|l| l.contains("dry run"))
        .expect(&stdout);
    assert!(!start_line.contains("reserve 20%"), "{start_line}");
}

#[cfg(unix)]
#[test]
fn finished_ideas_are_remembered_until_task_folder_is_discarded() {
    let (_tmp, root, config) = setup();
    let out_dir = root.join("nights");
    // Pin a task whose text matches one of the notes ideas, run with steady so it completes fast.
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "a menu bar moon that shows tokens left",
            "--for",
            "2m",
            "--agents",
            "steady",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    // History is stored in SLEEPYTOKEN_HOME/history.json and drops the finished idea from ranking.
    let history_path = root.join("state/history.json");
    assert!(history_path.is_file());
    let ideas_after = sleepytoken(&root, &config)
        .args(["ideas", "--json"])
        .output()
        .unwrap();
    assert!(ideas_after.status.success());
    let after_json: serde_json::Value = serde_json::from_slice(&ideas_after.stdout).unwrap();
    let after_texts: Vec<&str> = after_json
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["text"].as_str().unwrap())
        .collect();
    assert!(
        !after_texts.iter().any(|t| t.contains("menu bar moon")),
        "finished idea should be filtered out: {after_texts:?}"
    );

    // Discarding the finished task folder allows the idea to return.
    let history: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&history_path).unwrap()).unwrap();
    let task_dir = PathBuf::from(history[0]["dir"].as_str().unwrap());
    std::fs::remove_dir_all(&task_dir).unwrap();

    let ideas_restored = sleepytoken(&root, &config)
        .args(["ideas", "--json"])
        .output()
        .unwrap();
    assert!(ideas_restored.status.success());
    let restored_json: serde_json::Value = serde_json::from_slice(&ideas_restored.stdout).unwrap();
    let restored_texts: Vec<&str> = restored_json
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["text"].as_str().unwrap())
        .collect();
    assert!(
        restored_texts.iter().any(|t| t.contains("menu bar moon")),
        "discarded idea should be pickable again: {restored_texts:?}"
    );
}

#[test]
fn dry_run_with_at_reports_schedule_without_waiting() {
    let (_tmp, root, config) = setup();
    let out_dir = root.join("nights");
    let later = (chrono::Local::now() + chrono::Duration::hours(2))
        .format("%H:%M")
        .to_string();
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--dry-run",
            "--at",
            &later,
            "--for",
            "1h",
            "--agents",
            "sleepy",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("would wait until"), "{stdout}");
    assert!(stdout.contains("dry run"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn the_out_flag_expands_a_tilde_like_the_config_key() {
    let (_tmp, root, config) = setup();
    let nights = root.join("nights");
    let out = sleepytoken(&root, &config)
        .env("HOME", &root)
        .args([
            "run",
            "--for",
            "3m",
            "--agents",
            "steady",
            "--max-tasks",
            "1",
            "--out=~/nights",
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    assert!(
        std::fs::read_dir(&nights).unwrap().next().is_some(),
        "nothing was written under $HOME/nights: {stdout}"
    );
    assert!(
        !root.join("~").exists(),
        "a directory named ~ was made instead"
    );
}

/// A picker run that gives no list is logged in words: `could not pick: the reply had no JSON
/// list`, not the outcome's Rust name, `Failed("...")`.
#[cfg(unix)]
#[test]
fn a_picker_reply_without_a_list_is_logged_in_words() {
    let (_tmp, root, config) = setup();
    let chatty = root.join("chatty.sh");
    std::fs::write(
        &chatty,
        "#!/bin/sh\ncase \"$1\" in\n  *\"choosing work\"*) echo \"I would rather not pick tonight.\" ;;\n  *) printf '# Done\\n' > DONE.md ;;\nesac\n",
    )
    .unwrap();
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!("{text}[agents.chatty]\ncommand = {}\n", agent_cmd(&chatty)),
    )
    .unwrap();
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--for",
            "2m",
            "--agents",
            "chatty",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains("could not pick: the reply had no JSON list"),
        "{stdout}"
    );
    assert!(!stdout.contains("Failed("), "{stdout}");
}

/// A limit that lifts days later is logged with its day: `back at Thu 14:30`, not a bare
/// `14:30` that reads as later tonight.
#[cfg(unix)]
#[test]
fn a_limit_days_away_names_its_day() {
    let (_tmp, root, config) = setup();
    let weekly = root.join("weekly.sh");
    std::fs::write(
        &weekly,
        "#!/bin/sh\necho \"You've hit your weekly limit · try again in 3 days\"\nexit 1\n",
    )
    .unwrap();
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!("{text}[agents.weekly]\ncommand = {}\n", agent_cmd(&weekly)),
    )
    .unwrap();
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--for",
            "1m",
            "--agents",
            "weekly",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(root.join("nights"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let day = (chrono::Local::now() + chrono::Duration::days(3))
        .format("%a")
        .to_string();
    assert!(stdout.contains(&format!("back at {day} ")), "{stdout}");
}

#[cfg(unix)]
#[test]
fn ctrl_c_while_picking_stops_the_picker_and_keeps_the_pins() {
    let (_tmp, root, config) = setup();
    let out_dir = root.join("nights");
    // A picker that takes its time: it records its pid and then sleeps.
    let slow = root.join("slow.sh");
    std::fs::write(
        &slow,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n  *\"choosing work\"*) echo $$ > '{pid}'; exec sleep 60 ;;\nesac\n",
            pid = root.join("picker.pid").display()
        ),
    )
    .unwrap();
    let other = root.join("other.sh");
    std::fs::write(
        &other,
        format!(
            "#!/bin/sh\ntouch '{}'\n",
            root.join("other-started").display()
        ),
    )
    .unwrap();
    let mut text = std::fs::read_to_string(&config).unwrap();
    text = text.replace("first_pick = 2", "first_pick = 4\npicker = \"slow\"");
    text = text.replace("max_tasks = 2", "max_tasks = 4");
    text.push_str(&format!(
        "[agents.slow]\ncommand = {}\n[agents.other]\ncommand = {}\n",
        agent_cmd(&slow),
        agent_cmd(&other)
    ));
    std::fs::write(&config, text).unwrap();
    let pin = sleepytoken(&root, &config)
        .args(["pin", "write", "a", "haiku", "about", "tokens"])
        .output()
        .unwrap();
    assert!(pin.status.success());
    // A pin that is also tonight's prompt is dropped as a task, but it still
    // has to come back if the night stops before any work starts.
    let pin = sleepytoken(&root, &config)
        .args(["pin", "tidy", "the", "readme"])
        .output()
        .unwrap();
    assert!(pin.status.success());

    let night = sleepytoken(&root, &config)
        .args([
            "run",
            "tidy the readme",
            "--for",
            "3m",
            "--agents",
            "slow,other",
            "--out",
        ])
        .arg(&out_dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let pid_file = root.join("picker.pid");
    let waited = std::time::Instant::now();
    while std::fs::read_to_string(&pid_file).map_or(true, |p| p.trim().is_empty()) {
        assert!(
            waited.elapsed() < std::time::Duration::from_secs(30),
            "the picker never started"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let picker = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .to_string();
    let sent = Command::new("kill")
        .args(["-INT", &night.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    let out = night.wait_with_output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let alive = Command::new("kill")
        .args(["-0", &picker])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success();
    if alive {
        let _ = Command::new("kill").args(["-KILL", &picker]).status();
    }
    assert!(!alive, "the picker was left running\n{stdout}");
    assert!(
        !root.join("other-started").exists(),
        "another agent was asked to pick after Ctrl-C\n{stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("state/queue.md")).unwrap(),
        "- write a haiku about tokens\n- tidy the readme\n",
        "{stdout}"
    );
}

/// One agent that cannot choose more work does not end the search for the others.
#[cfg(unix)]
#[test]
fn a_failed_refill_leaves_the_picking_to_the_other_agent() {
    let (_tmp, root, config) = setup();
    let chatty = root.join("chatty.sh");
    std::fs::write(
        &chatty,
        "#!/bin/sh\ncase \"$1\" in\n  *\"choosing work\"*) echo \"I would rather not pick tonight.\" ;;\n  *) printf '# Done\\n' > DONE.md ;;\nesac\n",
    )
    .unwrap();
    // Picks one new idea each time it is asked.
    let picky = root.join("picky.sh");
    std::fs::write(
        &picky,
        format!(
            "#!/bin/sh\ncase \"$1\" in\n  *\"choosing work\"*) echo x >> '{log}'; n=$(grep -c x '{log}'); echo \"[{{\\\"title\\\":\\\"Idea number $n\\\",\\\"candidates\\\":[$n]}}]\" ;;\n  *) sleep 1; printf '# Done\\n' > DONE.md ;;\nesac\n",
            log = root.join("asked.log").display()
        ),
    )
    .unwrap();
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            "picker = \"picky\"\n{text}[agents.chatty]\ncommand = {}\n[agents.picky]\ncommand = {}\n",
            agent_cmd(&chatty),
            agent_cmd(&picky)
        )
        .replace("first_pick = 2", "first_pick = 1"),
    )
    .unwrap();

    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "--for",
            "2m",
            "--agents",
            "chatty,picky",
            "--max-tasks",
            "3",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    let (_, tasks) = night_tasks(&out_dir);
    assert_eq!(tasks.len(), 3, "{stdout}");
    assert!(
        stdout.contains("could not pick: the reply had no JSON list"),
        "{stdout}"
    );
}

#[cfg(unix)]
fn write_stop_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_stop_condition_before_the_night_keeps_the_agent_from_starting() {
    let (_tmp, root, config) = setup();
    let marker = root.join("stopped-ran");
    let agent_script = root.join("stopped.sh");
    std::fs::write(
        &agent_script,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .unwrap();
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_stop_script(&bin.join("stop.sh"), "#!/bin/sh\necho '{\"stop\": true}'\n");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            "{text}\n[stops.go]\ncommand = [\"~/bin/stop.sh\"]\n[agents.stopped]\ncommand = {}\nstop = \"go\"\n",
            agent_cmd(&agent_script)
        ),
    )
    .unwrap();
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .env("HOME", &root)
        .args([
            "run",
            "tiny stop test",
            "--for",
            "1m",
            "--agents",
            "stopped",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !marker.exists(),
        "the agent ran although its stop condition said stop\n{stdout}"
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
    assert!(
        events.contains(r#""kind":"idle","agent":"stopped""#),
        "{events}"
    );
    assert!(
        events.contains(r#"stop condition \"go\" asked to stop"#),
        "{events}"
    );
    let report = std::fs::read_to_string(night.join("REPORT.md")).unwrap();
    assert!(
        report.contains(r#"stopped by stop condition "go""#),
        "{report}"
    );
}

#[cfg(unix)]
#[test]
fn a_failed_stop_condition_stops_the_agent_and_logs_why() {
    let (_tmp, root, config) = setup();
    let marker = root.join("failed-stop-ran");
    let agent_script = root.join("stopped.sh");
    std::fs::write(
        &agent_script,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .unwrap();
    let stop = root.join("bad-stop.sh");
    write_stop_script(&stop, "#!/bin/sh\necho not-json\n");
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            "{text}\n[stops.go]\ncommand = [\"sh\", {}]\n[agents.stopped]\ncommand = {}\nstop = \"go\"\n",
            toml_str(&stop),
            agent_cmd(&agent_script)
        ),
    )
    .unwrap();
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "tiny stop failure test",
            "--for",
            "1m",
            "--agents",
            "stopped",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !marker.exists(),
        "the agent ran after its stop command failed"
    );
    assert!(
        stdout.contains(r#"stop condition "go" failed: invalid JSON"#),
        "{stdout}"
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
    assert!(
        events.contains(r#""kind":"fail","agent":"stopped""#),
        "{events}"
    );
    let report = std::fs::read_to_string(night.join("REPORT.md")).unwrap();
    assert!(report.contains("stop condition \"go\" failed"), "{report}");
}

#[cfg(unix)]
#[test]
fn a_stop_condition_recheck_time_lets_the_agent_resume() {
    let (_tmp, root, config) = setup();
    let count = root.join("stop-count");
    let stop = root.join("recheck-stop.sh");
    write_stop_script(
        &stop,
        &format!(
            "#!/bin/sh\nn=$(cat '{}' 2>/dev/null || echo 0)\nn=$((n + 1))\necho $n > '{}'\nif [ \"$n\" -eq 1 ]; then\n  at=$(date -u -d '+2 seconds' +%Y-%m-%dT%H:%M:%SZ 2>/dev/null || date -u -v+2S +%Y-%m-%dT%H:%M:%SZ)\n  printf '{{\"stop\": true, \"recheck_at\": \"%s\"}}\\n' \"$at\"\nelse\n  printf '{{\"stop\": false}}\\n'\nfi\n",
            count.display(),
            count.display()
        ),
    );
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            "{text}\n[stops.go]\ncommand = [\"sh\", {}]\n[agents.stopped]\ncommand = {}\nstop = \"go\"\n",
            toml_str(&stop),
            agent_cmd(&root.join("steady.sh"))
        ),
    )
    .unwrap();
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "tiny recheck test",
            "--for",
            "1m",
            "--agents",
            "stopped",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        std::fs::read_to_string(&count)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap()
            >= 2
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tasks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(night.join("tasks.json")).unwrap()).unwrap();
    assert_eq!(tasks[0]["status"], "done", "{stdout}");
    let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
    assert!(
        events.contains(r#"rechecking stop condition \"go\""#),
        "{events}"
    );
}

#[cfg(unix)]
#[test]
fn a_stop_condition_before_the_next_task_retires_the_agent() {
    let (_tmp, root, config) = setup();
    let count = root.join("next-task-count");
    let stop = root.join("next-stop.sh");
    write_stop_script(
        &stop,
        &format!(
            "#!/bin/sh\nn=$(cat '{}' 2>/dev/null || echo 0)\nn=$((n + 1))\necho $n > '{}'\nif [ \"$n\" -ge 4 ]; then echo '{{\"stop\": true}}'; else echo '{{\"stop\": false}}'; fi\n",
            count.display(),
            count.display()
        ),
    );
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            "{text}\n[stops.go]\ncommand = [\"sh\", {}]\n[agents.stopped]\ncommand = {}\nstop = \"go\"\n",
            toml_str(&stop),
            agent_cmd(&root.join("steady.sh"))
        ),
    )
    .unwrap();
    let pin = sleepytoken(&root, &config)
        .args(["pin", "the second task waits"])
        .output()
        .unwrap();
    assert!(pin.status.success());
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "the first task runs",
            "--for",
            "1m",
            "--agents",
            "stopped",
            "--max-tasks",
            "2",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tasks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(night.join("tasks.json")).unwrap()).unwrap();
    let tasks = tasks.as_array().unwrap();
    assert_eq!(tasks.len(), 2, "{stdout}");
    assert_eq!(tasks[0]["status"], "done", "{stdout}");
    assert_eq!(tasks[1]["status"], "pending", "{stdout}");
    let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
    assert!(
        events.contains(r#"stop condition \"go\" asked to stop"#),
        "{events}"
    );
}

#[cfg(unix)]
#[test]
fn a_stop_check_that_finishes_after_wake_does_not_start_a_task() {
    let (_tmp, root, config) = setup();
    let count = root.join("wake-count");
    let marker = root.join("wake-agent-ran");
    let agent_script = root.join("wake-agent.sh");
    std::fs::write(
        &agent_script,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .unwrap();
    let stop = root.join("wake-stop.sh");
    write_stop_script(
        &stop,
        &format!(
            "#!/bin/sh\nn=$(cat '{}' 2>/dev/null || echo 0)\nn=$((n + 1))\necho $n > '{}'\nif [ \"$n\" -eq 2 ]; then sleep 3; fi\nprintf '{{\"stop\": false}}\\n'\n",
            count.display(),
            count.display()
        ),
    );
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        format!(
            "{text}\n[stops.go]\ncommand = [\"sh\", {}]\n[agents.stopped]\ncommand = {}\nstop = \"go\"\n",
            toml_str(&stop),
            agent_cmd(&agent_script)
        ),
    )
    .unwrap();
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args([
            "run",
            "tiny wake test",
            "--for",
            "2s",
            "--agents",
            "stopped",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !marker.exists(),
        "the agent started after the stop check crossed wake\n{stdout}"
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let events = std::fs::read_to_string(night.join("events.jsonl")).unwrap();
    assert!(!events.contains(r#""kind":"phase""#), "{events}");
}

fn unusable_task(root: &Path, name: &str) -> String {
    let task = root.join(name);
    std::fs::create_dir_all(&task).unwrap();
    std::fs::write(task.join("TASK.md"), "# Continue this\nKind: build\n").unwrap();
    std::fs::write(task.join(".sleepytoken"), "occupied").unwrap();
    format!("continue {}", task.display())
}

#[cfg(unix)]
#[test]
fn a_pin_that_cannot_be_prepared_stays_queued_and_the_rest_runs() {
    let (_tmp, root, config) = setup();
    std::fs::remove_file(root.join("notes/ideas.md")).unwrap();
    let broken = unusable_task(&root, "continued");
    std::fs::create_dir_all(root.join("state")).unwrap();
    let queue = root.join("state/queue.md");
    std::fs::write(
        &queue,
        format!("- first pin\n- {broken}\n- third pin\n- waiting pin\n"),
    )
    .unwrap();
    let run = sleepytoken(&root, &config)
        .args([
            "run",
            "--for",
            "1m",
            "--agents",
            "steady",
            "--max-tasks",
            "3",
            "--out",
        ])
        .arg(root.join("nights"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(
        stdout.contains(&format!(
            "continued cannot be prepared, so \"{broken}\" stays in the queue: "
        )),
        "{stdout}"
    );
    assert!(stdout.contains("2 done, 0 in progress"), "{stdout}");
    assert_eq!(
        std::fs::read_to_string(queue).unwrap(),
        format!("- {broken}\n- waiting pin\n")
    );
}

#[test]
fn failed_preparation_restores_selected_pins_in_order() {
    let (_tmp, root, config) = setup();
    let [first, second] = ["first", "continued"].map(|name| unusable_task(&root, name));
    std::fs::create_dir_all(root.join("state")).unwrap();
    let queue = root.join("state/queue.md");
    let original = format!("- {first}\n- {second}\n- waiting pin\n");
    std::fs::write(&queue, &original).unwrap();
    let run = sleepytoken(&root, &config)
        .args([
            "run",
            "--for",
            "1m",
            "--agents",
            "steady",
            "--max-tasks",
            "2",
            "--out",
        ])
        .arg(root.join("nights"))
        .output()
        .unwrap();
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("could not prepare continued"), "{stderr}");
    assert_eq!(std::fs::read_to_string(queue).unwrap(), original);
}

#[cfg(unix)]
#[test]
fn a_failed_git_init_costs_the_checkpoints_and_not_the_night() {
    let (_tmp, root, config) = setup();
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_stop_script(&bin.join("git"), "#!/bin/sh\nexit 1\n");
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .args([
            "run",
            "tiny git test",
            "--for",
            "1m",
            "--agents",
            "steady",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stdout}\n{stderr}");
    assert!(
        stderr.contains("so this task has no checkpoints"),
        "{stderr}"
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tasks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(night.join("tasks.json")).unwrap()).unwrap();
    assert_eq!(tasks[0]["status"], "done", "{stdout}");
}

#[test]
fn a_night_names_the_queue_it_cannot_read() {
    let (_tmp, root, config) = setup();
    std::fs::create_dir_all(root.join("state")).unwrap();
    let queue = root.join("state/queue.md");
    let contents = b"- bad \xff\n";
    std::fs::write(&queue, contents).unwrap();
    let run = sleepytoken(&root, &config)
        .args(["run", "--for", "1m", "--agents", "steady", "--out"])
        .arg(root.join("nights"))
        .output()
        .unwrap();
    assert!(!run.status.success());
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("taking the pins") && stderr.contains("queue.md"),
        "{stderr}"
    );
    assert_eq!(std::fs::read(queue).unwrap(), contents);
}

#[test]
fn pin_reports_an_unreadable_queue_without_appending() {
    let (_tmp, root, config) = setup();
    std::fs::create_dir_all(root.join("state")).unwrap();
    let queue = root.join("state/queue.md");
    let contents = b"- bad \xff\n";
    std::fs::write(&queue, contents).unwrap();
    let result = sleepytoken(&root, &config)
        .args(["pin", "fix login"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    let error = String::from_utf8_lossy(&result.stderr);
    assert!(
        error.contains("reading") && error.contains("queue.md"),
        "{error}"
    );
    assert_eq!(std::fs::read(queue).unwrap(), contents);
}

/// `setup`, with `sleepy` kept for ideas only, a session of its own to mine, and a marker it
/// would leave if it were ever started.
#[cfg(unix)]
fn setup_ideas_only() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let (tmp, root, config) = setup();
    let sessions = root.join("sleepy-sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    std::fs::write(
        sessions.join("s.jsonl"),
        "{\"role\":\"user\",\"content\":\"we should add a sleepy session exporter later\"}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("sleepy.sh"),
        format!("touch {}\n", toml_str(&root.join("sleepy-started"))),
    )
    .unwrap();
    let text = std::fs::read_to_string(&config)
        .unwrap()
        .replace("first_pick = 2", "picker = \"sleepy\"\nfirst_pick = 2")
        .replace("only = [\"markdown\"]", "only = [\"markdown\", \"sleepy\"]")
        .replace(
            "[agents.sleepy]",
            &format!(
                "[agents.sleepy]\nwork = false\nsessions = [{}]",
                toml_str(&sessions)
            ),
        );
    std::fs::write(&config, text).unwrap();
    (tmp, root, config)
}

#[cfg(unix)]
#[test]
fn an_agent_with_work_off_is_mined_but_never_started() {
    let (_tmp, root, config) = setup_ideas_only();
    // A PATH with no coding agent on it, so only the two fake ones can run.
    let out = sleepytoken(&root, &config)
        .env("PATH", "/usr/bin:/bin")
        .args(["run", "--for", "5m", "--out"])
        .arg(root.join("nights"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains("sleepy is used for ideas only (work = false)"),
        "{stdout}"
    );
    assert!(!root.join("sleepy-started").exists(), "{stdout}");

    let ideas = sleepytoken(&root, &config)
        .env("PATH", "/usr/bin:/bin")
        .args(["ideas", "--json"])
        .output()
        .unwrap();
    let ideas = String::from_utf8_lossy(&ideas.stdout);
    assert!(ideas.contains("sleepy session exporter"), "{ideas}");
}

#[cfg(unix)]
#[test]
fn status_says_an_agent_is_used_for_ideas_only() {
    let (_tmp, root, config) = setup_ideas_only();
    let text = std::fs::read_to_string(&config).unwrap() + "[agents.codex]\nenabled = false\n";
    std::fs::write(&config, text).unwrap();
    let status = |args: &[&str]| {
        let out = sleepytoken(&root, &config)
            .env("PATH", "/usr/bin:/bin")
            .args(args)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let text = status(&["status"]);
    let line = text.lines().find(|l| l.contains("sleepy ")).unwrap();
    assert!(line.contains("ideas only (work = false)"), "{text}");
    assert!(!line.contains("runs until"), "{text}");

    let json: serde_json::Value = serde_json::from_str(&status(&["status", "--json"])).unwrap();
    let work = |name: &str| {
        json["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .unwrap()["work"]
            .clone()
    };
    assert_eq!(work("sleepy"), false, "{json}");
    assert_eq!(work("steady"), true, "{json}");
    assert_eq!(work("codex"), false, "{json}");
}

/// Adds `[templates.*]` to the config of `setup`, with the text files next to it.
#[cfg(unix)]
fn add_templates(root: &Path, config: &Path, tables: &str) {
    let text = std::fs::read_to_string(config).unwrap();
    std::fs::write(config, format!("{text}\n{tables}")).unwrap();
    std::fs::write(root.join("notes/ideas.md"), "").unwrap();
}

#[cfg(unix)]
fn night_tasks(out_dir: &Path) -> (PathBuf, Vec<serde_json::Value>) {
    let night = std::fs::read_dir(out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let tasks: serde_json::Value =
        serde_json::from_slice(&std::fs::read(night.join("tasks.json")).unwrap()).unwrap();
    (night, tasks.as_array().unwrap().clone())
}

#[cfg(unix)]
#[test]
fn a_template_runs_first_with_its_kind_title_and_extra_text() {
    let (_tmp, root, config) = setup();
    add_templates(
        &root,
        &config,
        "[templates.science]\nfile = \"science.md\"\nkind = \"research\"\n",
    );
    std::fs::write(
        root.join("science.md"),
        "continue the literature search from my profile\n",
    )
    .unwrap();
    let pin = sleepytoken(&root, &config)
        .args(["pin", "write a haiku about tokens"])
        .output()
        .unwrap();
    assert!(pin.status.success());
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args(["run", "--template", "science", "focus on battery materials"])
        .args([
            "--for",
            "3m",
            "--agents",
            "steady",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let (night, tasks) = night_tasks(&out_dir);
    assert_eq!(tasks.len(), 1, "{stdout}");
    assert_eq!(tasks[0]["title"], "science");
    assert_eq!(tasks[0]["kind"], "research");
    assert_eq!(tasks[0]["status"], "done", "{stdout}");
    let task_md = std::fs::read_to_string(night.join("science/TASK.md")).unwrap();
    assert!(
        task_md.contains(
            "continue the literature search from my profile\n\nfocus on battery materials"
        ),
        "{task_md}"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("state/queue.md")).unwrap(),
        "- write a haiku about tokens\n"
    );
}

#[cfg(unix)]
#[test]
fn a_finished_template_does_not_hide_ideas_made_of_its_words() {
    let (_tmp, root, config) = setup();
    add_templates(
        &root,
        &config,
        "[templates.science]\nprompt = \"Survey recent coral reef acoustic papers, compare fish species detection, propose testable pilot experiments\"\n",
    );
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args(["run", "--template", "science"])
        .args([
            "--for",
            "3m",
            "--agents",
            "steady",
            "--max-tasks",
            "1",
            "--out",
        ])
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(out.status.success());
    let (_, tasks) = night_tasks(&out_dir);
    assert_eq!(tasks[0]["status"], "done");

    std::fs::write(
        root.join("notes/ideas.md"),
        "- [ ] Compare coral reef acoustic fish species detection papers\n",
    )
    .unwrap();
    let ideas = sleepytoken(&root, &config).arg("ideas").output().unwrap();
    let stdout = String::from_utf8_lossy(&ideas.stdout);
    assert!(stdout.contains("Compare coral reef"), "{stdout}");
}

#[cfg(unix)]
#[test]
fn a_dry_run_shows_the_template_first() {
    let (_tmp, root, config) = setup();
    add_templates(
        &root,
        &config,
        "[templates.science]\nprompt = \"Read my profile\"\nkind = \"research\"\ntitle = \"New directions\"\n",
    );
    let out = sleepytoken(&root, &config)
        .env("NO_COLOR", "1")
        .args(["run", "--template", "science", "--dry-run"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stdout}");
    assert!(
        stdout.contains("New directions · research · template"),
        "{stdout}"
    );
}

#[cfg(unix)]
#[test]
fn a_wrong_template_fails_before_the_night_and_keeps_the_pins() {
    let (_tmp, root, config) = setup();
    add_templates(
        &root,
        &config,
        "[templates.science]\nfile = \"missing.md\"\n",
    );
    let pin = sleepytoken(&root, &config)
        .args(["pin", "write a haiku about tokens"])
        .output()
        .unwrap();
    assert!(pin.status.success());
    let out_dir = root.join("nights");
    for (args, message) in [
        (&["--template", "scince"][..], "defined: science"),
        (
            &["--template", "science", "--at", "03:00"][..],
            "missing.md",
        ),
        (
            &["--template", "science", "--repo", "."][..],
            "cannot be used with",
        ),
    ] {
        let out = sleepytoken(&root, &config)
            .arg("run")
            .args(args)
            .arg("--out")
            .arg(&out_dir)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{args:?}");
        assert!(stderr.contains(message), "{args:?}: {stderr}");
    }
    assert!(!out_dir.exists());
    assert_eq!(
        std::fs::read_to_string(root.join("state/queue.md")).unwrap(),
        "- write a haiku about tokens\n"
    );
    // The broken template stops only the run that asks for it.
    let ideas = sleepytoken(&root, &config).arg("ideas").output().unwrap();
    assert!(ideas.status.success());
}

/// One short night with the `steady` agent, and its night folder. `extra` goes at the top of
/// the config.
#[cfg(unix)]
fn night_with(extra: &str) -> (tempfile::TempDir, PathBuf) {
    let (tmp, root, config) = setup();
    let text = std::fs::read_to_string(&config).unwrap();
    std::fs::write(&config, format!("{extra}{text}")).unwrap();
    let out_dir = root.join("nights");
    let out = sleepytoken(&root, &config)
        .args(["run", "--for", "3m", "--agents", "steady", "--out"])
        .arg(&out_dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let night = std::fs::read_dir(&out_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    (tmp, night)
}

#[cfg(unix)]
#[test]
fn a_night_writes_a_pdf_report_when_the_config_asks() {
    let (_tmp, night) = night_with("pdf_report = true\n");
    assert!(night.join("REPORT.md").is_file());
    let pdf = std::fs::read(night.join("REPORT.pdf")).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
}

#[cfg(unix)]
#[test]
fn a_night_writes_no_pdf_report_unless_asked() {
    let (_tmp, night) = night_with("");
    assert!(night.join("REPORT.md").is_file());
    assert!(!night.join("REPORT.pdf").exists());
}
