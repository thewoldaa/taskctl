//! End-to-end tests: run the real binary in a throwaway directory.
//!
//! Each test gets its own `TASKCTL_FILE`, so tests are safe to run in
//! parallel and never touch the user's real task list. Because stdout is a
//! pipe here, the CLI must produce plain ASCII with no ANSI escapes.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("taskctl-e2e-{}-{}", std::process::id(), id));
        std::fs::create_dir_all(&dir).unwrap();
        Sandbox { dir }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("tasks.tsv")
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_taskctl"))
            .args(args)
            .env("TASKCTL_FILE", self.file())
            .output()
            .expect("failed to start taskctl")
    }

    fn stdout(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "taskctl {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn add_then_list_round_trips() {
    let sandbox = Sandbox::new();

    let added = sandbox.stdout(&["add", "Buy", "milk"]);
    assert!(added.contains("added #1"), "{added}");
    assert!(added.contains("Buy milk"), "{added}");

    let listing = sandbox.stdout(&["list"]);
    assert!(listing.contains("TASKS (1)"), "{listing}");
    assert!(listing.contains("[ ]"), "{listing}");
    assert!(listing.contains("Buy milk"), "{listing}");
    assert!(listing.contains("1 open, 0 done"), "{listing}");
}

#[test]
fn done_hides_task_from_default_list_but_not_from_all() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "write docs"]);

    let marked = sandbox.stdout(&["done", "1"]);
    assert!(marked.contains("1 task marked done"), "{marked}");

    let open_only = sandbox.stdout(&["list"]);
    assert!(open_only.contains("TASKS (0)"), "{open_only}");
    assert!(open_only.contains("no tasks match"), "{open_only}");

    let all = sandbox.stdout(&["list", "--all"]);
    assert!(all.contains("write docs"), "{all}");
    assert!(all.contains("[x]"), "{all}");
    assert!(all.contains("0 open, 1 done"), "{all}");
}

#[test]
fn undone_brings_a_task_back() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "reopen me"]);
    sandbox.stdout(&["done", "1"]);

    let reopened = sandbox.stdout(&["undone", "1"]);
    assert!(reopened.contains("1 task marked open"), "{reopened}");

    assert!(sandbox.stdout(&["list"]).contains("reopen me"));
}

#[test]
fn removing_a_task_deletes_it() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "temporary"]);

    let removed = sandbox.stdout(&["rm", "1"]);
    assert!(removed.contains("removed #1"), "{removed}");
    assert!(removed.contains("temporary"), "{removed}");

    let listing = sandbox.stdout(&["list", "--all"]);
    assert!(listing.contains("TASKS (0)"), "{listing}");
    assert!(listing.contains("no tasks yet"), "{listing}");
}

#[test]
fn ids_are_not_reused_after_removal() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "one"]);
    sandbox.stdout(&["add", "two"]);
    sandbox.stdout(&["rm", "2"]);

    assert!(sandbox.stdout(&["add", "three"]).contains("added #3"));
}

#[test]
fn clear_done_keeps_open_tasks() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "keep"]);
    sandbox.stdout(&["add", "drop"]);
    sandbox.stdout(&["done", "2"]);

    let cleared = sandbox.stdout(&["clear", "--done"]);
    assert!(cleared.contains("cleared 1 finished task"), "{cleared}");

    let listing = sandbox.stdout(&["list", "--all"]);
    assert!(listing.contains("keep"), "{listing}");
    assert!(!listing.contains("drop"), "{listing}");
}

#[test]
fn titles_with_tabs_and_newlines_survive_a_round_trip() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "tab\there"]);

    // Storage keeps the tab (escaped on disk); rendering neutralises it so a
    // title can never inject control characters into the terminal.
    let listing = sandbox.stdout(&["list"]);
    assert!(listing.contains("tab here"), "{listing}");
    assert!(!listing.contains('\t'), "{listing:?}");

    // The on-disk format must still be one line per task.
    let raw = std::fs::read_to_string(sandbox.file()).unwrap();
    let task_lines = raw.lines().filter(|line| !line.starts_with('#')).count();
    assert_eq!(task_lines, 1, "storage file: {raw}");
    assert!(raw.contains("tab\\there"), "storage file: {raw}");
}

#[test]
fn stats_reports_counts_progress_and_the_active_file() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "first"]);
    sandbox.stdout(&["add", "second"]);
    sandbox.stdout(&["done", "2"]);

    let stats = sandbox.stdout(&["stats"]);
    for line in [
        format!("{:<9}{}", "open", 1),
        format!("{:<9}{}", "done", 1),
        format!("{:<9}{}", "total", 2),
    ] {
        assert!(stats.contains(&line), "missing {line:?} in:\n{stats}");
    }
    assert!(stats.contains("50%"), "{stats}");
    assert!(stats.contains("file"), "{stats}");
    assert!(stats.contains("tasks.tsv"), "{stats}");
}

#[test]
fn missing_id_exits_with_code_1() {
    let sandbox = Sandbox::new();
    let output = sandbox.run(&["done", "99"]);

    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("no task with id 99"), "{stderr}");
}

#[test]
fn a_failed_batch_does_not_partially_save() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "first"]);

    let output = sandbox.run(&["done", "1", "42"]);
    assert_eq!(output.status.code(), Some(1));

    // Task 1 must still be open because the batch was rejected up front.
    let listing = sandbox.stdout(&["list"]);
    assert!(listing.contains("first"), "{listing}");
    assert!(listing.contains("[ ]"), "{listing}");
}

#[test]
fn usage_mistakes_exit_with_code_2() {
    let sandbox = Sandbox::new();

    for args in [
        vec!["list", "--bogus"],
        vec!["clear"],
        vec!["add"],
        vec!["done", "abc"],
        vec!["frobnicate"],
    ] {
        let output = sandbox.run(&args);
        assert_eq!(output.status.code(), Some(2), "args: {args:?}");
    }
}

#[test]
fn help_and_version_succeed_without_touching_the_file() {
    let sandbox = Sandbox::new();

    let help = sandbox.stdout(&["help"]);
    for heading in ["USAGE", "COMMANDS", "OPTIONS", "EXAMPLES"] {
        assert!(help.contains(heading), "missing {heading} in:\n{help}");
    }

    let version = sandbox.stdout(&["version"]);
    assert!(version.starts_with("taskctl "), "{version}");

    assert!(!sandbox.file().exists());
}

#[test]
fn show_prints_one_task_in_detail() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "inspect me"]);

    let detail = sandbox.stdout(&["show", "1"]);
    assert!(detail.contains("#1"), "{detail}");
    assert!(detail.contains("inspect me"), "{detail}");
    assert!(detail.contains("state"), "{detail}");
    assert!(detail.contains("open"), "{detail}");
    assert!(detail.contains("created"), "{detail}");
}

#[test]
fn running_without_a_command_opens_the_dashboard() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "Buy milk"]);

    let dashboard = sandbox.stdout(&[]);
    assert!(dashboard.contains("taskctl"), "{dashboard}");
    assert!(dashboard.contains("OPEN"), "{dashboard}");
    assert!(dashboard.contains("DONE"), "{dashboard}");
    assert!(dashboard.contains("Buy milk"), "{dashboard}");
    assert!(dashboard.contains("1 open | 0 done"), "{dashboard}");
    assert!(dashboard.is_ascii(), "{dashboard}");
}

#[test]
fn piped_output_is_plain_ascii() {
    let sandbox = Sandbox::new();
    sandbox.stdout(&["add", "plain output"]);

    for args in [
        vec![],
        vec!["dashboard"],
        vec!["list"],
        vec!["list", "--all"],
        vec!["stats"],
        vec!["help"],
    ] {
        let text = sandbox.stdout(&args);
        assert!(
            !text.contains('\u{1b}'),
            "unexpected ANSI escape in {args:?}: {text:?}"
        );
        assert!(text.is_ascii(), "non-ASCII output in {args:?}: {text:?}");
    }
}

#[test]
fn the_file_can_be_overridden_per_call() {
    let sandbox = Sandbox::new();
    let custom = sandbox.dir.join("custom.tsv");

    let output = Command::new(env!("CARGO_BIN_EXE_taskctl"))
        .args(["--file", custom.to_str().unwrap(), "add", "custom file"])
        .env("TASKCTL_FILE", sandbox.file())
        .output()
        .unwrap();

    assert!(output.status.success());
    assert!(custom.exists());
    assert!(!sandbox.file().exists());
}

#[test]
fn concurrent_writers_do_not_lose_updates() {
    let sandbox = Sandbox::new();
    let binary = env!("CARGO_BIN_EXE_taskctl");

    let mut children = Vec::new();
    for index in 0..8 {
        let child = Command::new(binary)
            .args(["add", &format!("concurrent {index}")])
            .env("TASKCTL_FILE", sandbox.file())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("failed to start taskctl");
        children.push(child);
    }
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }

    let listing = sandbox.stdout(&["list", "--all"]);
    for index in 0..8 {
        assert!(
            listing.contains(&format!("concurrent {index}")),
            "missing task {index}:\n{listing}"
        );
    }
}
