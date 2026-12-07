//! Command-line parsing, dispatch, and output rendering.
//!
//! All user-facing text is produced by [`render`], which returns a `String`
//! instead of printing directly. That keeps the binary a thin wrapper and lets
//! tests assert on exact output without capturing stdout.
//!
//! Styling is delegated to [`Ui`](crate::ui::Ui): colour and glyphs only appear
//! on a terminal, so piped output stays plain ASCII.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;

use crate::error::{AppError, Result};
use crate::store::Store;
use crate::task::{Status, Task};
use crate::time;
use crate::ui::{Ui, clean};

/// Longest title shown in the list before it is shortened.
const MAX_TITLE: usize = 48;

/// Width of the progress bar in `stats`.
const BAR_WIDTH: usize = 20;

/// Inner width of the dashboard frame (between the outer borders).
const DASH_WIDTH: usize = 72;

/// Inner width of the dashboard's left panel.
const DASH_LEFT: usize = 34;

/// Tasks shown per dashboard panel before the rest are summarised.
const DASH_MAX_ROWS: usize = 6;

/// Global options plus the command to run.
#[derive(Debug)]
pub struct Options {
    /// Overrides the default task file location.
    pub file: Option<PathBuf>,
    /// Disables colour and glyphs, even on a terminal.
    pub no_color: bool,
    /// What to do.
    pub command: Command,
}

/// A parsed command.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Show the TEDI-style overview of open and done tasks.
    Dashboard,
    /// Create a task.
    Add { title: String },
    /// Show tasks, optionally filtered.
    List { all: bool, status: Option<Status> },
    /// Set the status of one or more tasks.
    SetStatus { ids: Vec<u64>, status: Status },
    /// Delete one or more tasks.
    Remove { ids: Vec<u64> },
    /// Delete all finished tasks.
    ClearDone,
    /// Show a single task in detail.
    Show { id: u64 },
    /// Show counts and progress.
    Stats,
    /// Print the help screen.
    Help,
    /// Print the version.
    Version,
}

impl Command {
    /// True when running this command writes the task file.
    fn mutates(&self) -> bool {
        matches!(
            self,
            Command::Add { .. }
                | Command::SetStatus { .. }
                | Command::Remove { .. }
                | Command::ClearDone
        )
    }
}

/// Parse the raw arguments (without the program name).
pub fn parse(raw: Vec<String>) -> Result<Options> {
    let mut file = None;
    let mut no_color = false;
    let mut rest = Vec::new();
    let mut literal = false;
    let mut args = raw.into_iter();

    while let Some(arg) = args.next() {
        if literal {
            rest.push(arg);
            continue;
        }
        match arg.as_str() {
            // Everything after `--` is positional, so a title may start with `-`.
            "--" => literal = true,
            "--no-color" => no_color = true,
            "--file" | "-f" => {
                let value = args
                    .next()
                    .ok_or_else(|| AppError::usage("--file needs a path"))?;
                file = Some(PathBuf::from(value));
            }
            other => match other.strip_prefix("--file=") {
                Some("") => return Err(AppError::usage("--file needs a path")),
                Some(value) => file = Some(PathBuf::from(value)),
                None => rest.push(arg),
            },
        }
    }

    Ok(Options {
        file,
        no_color,
        command: parse_command(rest)?,
    })
}

/// Parse and run, writing the rendered output to stdout.
pub fn run(args: Vec<String>) -> Result<()> {
    let text = render(args)?;
    let mut stdout = std::io::stdout().lock();
    match stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
    {
        Ok(()) => Ok(()),
        // `taskctl list | head` closes the pipe early; that is not an error.
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(source) => Err(AppError::Io {
            path: PathBuf::from("<stdout>"),
            source,
        }),
    }
}

/// Parse and run, returning everything that should be printed.
pub fn render(args: Vec<String>) -> Result<String> {
    let options = parse(args)?;
    let ui = if options.no_color {
        Ui::plain()
    } else {
        Ui::detect()
    };
    render_with(options, &ui)
}

/// Render a parsed command with explicit styling.
pub fn render_with(options: Options, ui: &Ui) -> Result<String> {
    let mut out = String::new();
    execute(options, ui, &mut out)?;
    Ok(out)
}

/// Resolve the task file path from flags, the environment, or the home dir.
pub fn resolve_path(explicit: Option<PathBuf>) -> PathBuf {
    if let Some(path) = explicit {
        return path;
    }
    if let Some(path) = std::env::var_os("TASKCTL_FILE")
        && !path.is_empty()
    {
        return PathBuf::from(path);
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".taskctl").join("tasks.tsv")
}

fn execute(options: Options, ui: &Ui, out: &mut String) -> Result<()> {
    match options.command {
        Command::Help => {
            out.push_str(&help_text(ui));
            return Ok(());
        }
        Command::Version => {
            writeln!(out, "taskctl {}", env!("CARGO_PKG_VERSION")).unwrap();
            return Ok(());
        }
        _ => {}
    }

    let mut store = if options.command.mutates() {
        Store::open_locked(resolve_path(options.file))?
    } else {
        Store::open(resolve_path(options.file))?
    };

    match options.command {
        Command::Dashboard => render_dashboard(out, store.tasks(), ui, store.counts()),
        Command::Add { title } => {
            let id = store.add(title);
            store.save()?;
            let task = store.require(id)?;
            let title = clean(&task.title);
            writeln!(
                out,
                "  {} added {}  {}",
                ui.ok(),
                ui.dim(&format!("#{}", task.id)),
                title
            )
            .unwrap();
        }
        Command::List { all, status } => {
            let tasks: Vec<&Task> = store
                .tasks()
                .iter()
                .filter(|task| match status {
                    Some(wanted) => task.status == wanted,
                    None => all || task.status == Status::Todo,
                })
                .collect();
            render_list(out, &tasks, ui, store.counts());
        }
        Command::SetStatus { mut ids, status } => {
            ids.sort_unstable();
            ids.dedup();
            let mut changed = 0;
            for &id in &ids {
                if store.require(id)?.status != status {
                    changed += 1;
                }
            }
            for &id in &ids {
                store.set_status(id, status)?;
            }
            store.save()?;
            writeln!(
                out,
                "  {} {} marked {}",
                ui.ok(),
                plural(changed, "task"),
                ui.dim(status_word(status))
            )
            .unwrap();
        }
        Command::Remove { mut ids } => {
            ids.sort_unstable();
            ids.dedup();
            for &id in &ids {
                store.require(id)?;
            }
            let mut removed = Vec::with_capacity(ids.len());
            for &id in &ids {
                removed.push(store.remove(id)?);
            }
            store.save()?;
            for task in &removed {
                let title = clean(&task.title);
                writeln!(
                    out,
                    "  {} removed {}  {}",
                    ui.bad(),
                    ui.dim(&format!("#{}", task.id)),
                    title
                )
                .unwrap();
            }
        }
        Command::ClearDone => {
            let removed = store.clear(Status::Done);
            store.save()?;
            writeln!(
                out,
                "  {} cleared {}",
                ui.bad(),
                plural(removed, "finished task")
            )
            .unwrap();
        }
        Command::Show { id } => {
            let task = store.require(id)?;
            let title = truncate(&clean(&task.title), DASH_WIDTH - 1, ui.ellipsis());
            let label = |text: &str| format!("{text:<9}");
            let rows = vec![
                PanelRow::Line(title.clone(), ui.bold(&title)),
                PanelRow::Rule,
                PanelRow::Line(
                    format!(
                        "{}{}  {}",
                        label("state"),
                        ui.state_plain(task.status),
                        status_word(task.status)
                    ),
                    format!(
                        "{}{}  {}",
                        ui.dim(&label("state")),
                        ui.state(task.status),
                        status_word(task.status)
                    ),
                ),
                PanelRow::Line(
                    format!("{}{}", label("created"), time::format_utc(task.created)),
                    format!(
                        "{}{}",
                        ui.dim(&label("created")),
                        time::format_utc(task.created)
                    ),
                ),
            ];
            out.push_str(&panel(ui, &format!("#{id}"), &rows));
        }
        Command::Stats => {
            let (open, done) = store.counts();
            let total = open + done;
            let label = |text: &str| format!("{text:<9}");
            let mut rows = Vec::new();
            let path = truncate_left(
                &clean(&store.path().display().to_string()),
                DASH_WIDTH - 10,
                ui.ellipsis(),
            );
            rows.push(PanelRow::Line(
                format!("{}{}", label("file"), path),
                format!("{}{}", ui.dim(&label("file")), ui.dim(&path)),
            ));
            for (name, value) in [("open", open), ("done", done), ("total", total)] {
                rows.push(PanelRow::Line(
                    format!("{}{value}", label(name)),
                    format!("{}{value}", ui.dim(&label(name))),
                ));
            }
            if let (Some(percent), Some(filled)) =
                (scaled(done, total, 100), scaled(done, total, BAR_WIDTH))
            {
                rows.push(PanelRow::Line(
                    format!(
                        "{}{}  {percent}%",
                        label("progress"),
                        ui.bar_plain(filled, BAR_WIDTH)
                    ),
                    format!(
                        "{}{}  {}",
                        ui.dim(&label("progress")),
                        ui.bar(filled, BAR_WIDTH),
                        ui.dim(&format!("{percent}%"))
                    ),
                ));
            }
            out.push_str(&panel(ui, "STATS", &rows));
        }
        Command::Help | Command::Version => unreachable!("handled before the store is opened"),
    }

    Ok(())
}

fn render_list(out: &mut String, tasks: &[&Task], ui: &Ui, totals: (usize, usize)) {
    writeln!(
        out,
        "  {}",
        ui.bold_cyan(&format!("TASKS ({})", tasks.len()))
    )
    .unwrap();
    out.push('\n');

    if tasks.is_empty() {
        let message = if totals.0 + totals.1 == 0 {
            "no tasks yet - add one with: taskctl add <title>"
        } else {
            "no tasks match that filter"
        };
        writeln!(out, "  {}", ui.dim(message)).unwrap();
        return;
    }

    let titles: Vec<String> = tasks
        .iter()
        .map(|task| truncate(&clean(&task.title), MAX_TITLE, ui.ellipsis()))
        .collect();
    let width = titles
        .iter()
        .map(|title| title.chars().count())
        .max()
        .unwrap_or(0);

    for (task, title) in tasks.iter().zip(&titles) {
        writeln!(
            out,
            "  {:>3}  {}  {:<width$}  {}",
            task.id,
            ui.state(task.status),
            title,
            ui.dim(&time::format_date(task.created)),
            width = width
        )
        .unwrap();
    }

    out.push('\n');
    writeln!(
        out,
        "  {}",
        ui.dim(&format!("{} open, {} done", totals.0, totals.1))
    )
    .unwrap();
}

/// The TEDI-style overview: a framed header, an OPEN/DONE split, and a footer
/// with the next commands. Fixed width so it lines up in any terminal.
fn render_dashboard(out: &mut String, tasks: &[Task], ui: &Ui, totals: (usize, usize)) {
    const RIGHT: usize = DASH_WIDTH - DASH_LEFT - 1;

    let border = ui.border();
    let (open, done) = totals;
    let dot = ui.dot_plain();

    let left_plain = format!("{} taskctl ", border.horizontal);
    let left_rendered = format!("{} {} ", border.horizontal, ui.accent("taskctl"));
    let counts_plain = format!("{open} open {dot} {done} done");
    let right_plain = format!(" {counts_plain} {}", border.horizontal);
    let right_rendered = format!(" {} {}", ui.dim(&counts_plain), border.horizontal);
    let fill = DASH_WIDTH.saturating_sub(left_plain.chars().count() + right_plain.chars().count());
    writeln!(
        out,
        "  {}{}{}{}{}",
        border.top_left,
        left_rendered,
        ui.dim(&border.horizontal.repeat(fill)),
        right_rendered,
        border.top_right
    )
    .unwrap();

    writeln!(
        out,
        "  {}{}{}{}{}",
        border.tee_right,
        ui.dim(&border.horizontal.repeat(DASH_LEFT)),
        border.tee_down,
        ui.dim(&border.horizontal.repeat(RIGHT)),
        border.tee_left
    )
    .unwrap();

    let open_tasks: Vec<&Task> = tasks
        .iter()
        .filter(|task| task.status == Status::Todo)
        .collect();
    let done_tasks: Vec<&Task> = tasks
        .iter()
        .filter(|task| task.status == Status::Done)
        .collect();

    let mut left_rows = dashboard_rows(ui, &open_tasks, DASH_LEFT);
    let mut right_rows = dashboard_rows(ui, &done_tasks, RIGHT);
    left_rows.insert(
        0,
        (
            format!(" OPEN  {open}"),
            format!(" {}  {}", ui.bold_yellow("OPEN"), ui.dim(&open.to_string())),
        ),
    );
    right_rows.insert(
        0,
        (
            format!(" DONE  {done}"),
            format!(" {}  {}", ui.bold_green("DONE"), ui.dim(&done.to_string())),
        ),
    );
    // A blank row under each title keeps the panels breathing.
    left_rows.insert(1, (String::new(), String::new()));
    right_rows.insert(1, (String::new(), String::new()));

    let row_count = left_rows.len().max(right_rows.len());
    for index in 0..row_count {
        let (left_plain, left_rendered) = left_rows.get(index).cloned().unwrap_or_default();
        let (right_plain, right_rendered) = right_rows.get(index).cloned().unwrap_or_default();
        writeln!(
            out,
            "  {}{}{}{}{}",
            border.vertical,
            fit(&left_plain, &left_rendered, DASH_LEFT),
            border.vertical,
            fit(&right_plain, &right_rendered, RIGHT),
            border.vertical
        )
        .unwrap();
    }

    writeln!(
        out,
        "  {}{}{}{}{}",
        border.tee_right,
        ui.dim(&border.horizontal.repeat(DASH_LEFT)),
        border.tee_up,
        ui.dim(&border.horizontal.repeat(RIGHT)),
        border.tee_left
    )
    .unwrap();

    let hints = format!("add <title> {dot} done <id> {dot} list --all {dot} stats {dot} help");
    writeln!(
        out,
        "  {}{}{}",
        border.vertical,
        fit(
            &format!(" {hints}"),
            &format!(" {}", ui.dim(&hints)),
            DASH_WIDTH
        ),
        border.vertical
    )
    .unwrap();

    writeln!(
        out,
        "  {}{}{}",
        border.bottom_left,
        ui.dim(&border.horizontal.repeat(DASH_WIDTH)),
        border.bottom_right
    )
    .unwrap();
}

fn dashboard_rows(ui: &Ui, tasks: &[&Task], width: usize) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for task in tasks.iter().take(DASH_MAX_ROWS) {
        rows.push(dashboard_row(ui, task, width));
    }
    if tasks.len() > DASH_MAX_ROWS {
        let extra = tasks.len() - DASH_MAX_ROWS;
        let text = format!("+{extra} more");
        rows.push((format!(" {text}"), format!(" {}", ui.dim(&text))));
    }
    if rows.is_empty() {
        rows.push((
            " nothing here".to_string(),
            format!(" {}", ui.dim("nothing here")),
        ));
    }
    rows
}

fn dashboard_row(ui: &Ui, task: &Task, width: usize) -> (String, String) {
    let prefix = format!(" {} {:>3}  ", ui.state_plain(task.status), task.id);
    let available = width.saturating_sub(prefix.chars().count() + 1);
    let title = truncate(&clean(&task.title), available, ui.ellipsis());
    (
        format!("{prefix}{title}"),
        format!(" {} {:>3}  {}", ui.state(task.status), task.id, title),
    )
}

/// Pad `rendered` with spaces until its visible width (measured on `plain`)
/// reaches `width`. Styling codes in `rendered` are invisible.
fn fit(plain: &str, rendered: &str, width: usize) -> String {
    let visible = plain.chars().count();
    let mut out = String::with_capacity(rendered.len() + width.saturating_sub(visible));
    out.push_str(rendered);
    if visible < width {
        out.push_str(&" ".repeat(width - visible));
    }
    out
}

/// A framed panel, either a full-width box or a two-column dashboard.
enum PanelRow {
    Line(String, String),
    Rule,
}

fn panel(ui: &Ui, title: &str, rows: &[PanelRow]) -> String {
    let border = ui.border();
    let mut out = String::new();

    let head_plain = format!("{} {title} ", border.horizontal);
    let head_rendered = format!("{} {} ", border.horizontal, ui.accent(title));
    let fill = DASH_WIDTH.saturating_sub(head_plain.chars().count());
    writeln!(
        out,
        "  {}{}{}{}",
        border.top_left,
        head_rendered,
        ui.dim(&border.horizontal.repeat(fill)),
        border.top_right
    )
    .unwrap();

    for row in rows {
        match row {
            PanelRow::Rule => writeln!(
                out,
                "  {}{}{}",
                border.tee_right,
                ui.dim(&border.horizontal.repeat(DASH_WIDTH)),
                border.tee_left
            )
            .unwrap(),
            PanelRow::Line(plain, rendered) => writeln!(
                out,
                "  {}{}{}",
                border.vertical,
                fit(&format!(" {plain}"), &format!(" {rendered}"), DASH_WIDTH),
                border.vertical
            )
            .unwrap(),
        }
    }

    writeln!(
        out,
        "  {}{}{}",
        border.bottom_left,
        ui.dim(&border.horizontal.repeat(DASH_WIDTH)),
        border.bottom_right
    )
    .unwrap();
    out
}

fn help_text(ui: &Ui) -> String {
    let mut out = String::new();
    writeln!(
        out,
        "{}",
        ui.bold(&format!(
            "taskctl {} - a small task manager for the terminal",
            env!("CARGO_PKG_VERSION")
        ))
    )
    .unwrap();
    out.push('\n');

    let sections: [(&str, &str); 4] = [
        ("USAGE", "  taskctl [options] <command> [args]\n"),
        (
            "COMMANDS",
            "  dashboard          overview of open and done tasks (default)\n\
             \x20 add <title>        add a task\n\
             \x20 list               list open tasks (--all, --status todo|done)\n\
             \x20 done <id>...       mark tasks done\n\
             \x20 undone <id>...     mark tasks open again\n\
             \x20 rm <id>...         delete tasks\n\
             \x20 clear --done       delete finished tasks\n\
             \x20 show <id>          show one task in detail\n\
             \x20 stats              counts, file location, progress\n\
             \x20 help               show this help\n\
             \x20 version            show the version\n",
        ),
        (
            "OPTIONS",
            "  -f, --file <path>  task file (default: $TASKCTL_FILE or ~/.taskctl/tasks.tsv)\n\
             \x20     --no-color     disable colour\n\
             \x20 -h, --help         show this help\n",
        ),
        (
            "EXAMPLES",
            "  taskctl add buy milk\n  taskctl done 1\n  taskctl list --all\n",
        ),
    ];

    for (heading, body) in sections {
        writeln!(out, "{}", ui.bold_cyan(heading)).unwrap();
        out.push_str(body);
        out.push('\n');
    }
    out
}

fn parse_command(args: Vec<String>) -> Result<Command> {
    let mut args = args.into_iter();
    let Some(name) = args.next() else {
        return Ok(Command::Dashboard);
    };

    match name.as_str() {
        "dashboard" | "dash" | "board" => {
            reject_extra(args)?;
            Ok(Command::Dashboard)
        }
        "add" => Ok(Command::Add {
            title: collect_title(args)?,
        }),
        "list" | "ls" => parse_list(args),
        "done" => Ok(Command::SetStatus {
            ids: collect_ids(args, "done")?,
            status: Status::Done,
        }),
        "undone" => Ok(Command::SetStatus {
            ids: collect_ids(args, "undone")?,
            status: Status::Todo,
        }),
        "rm" | "remove" => Ok(Command::Remove {
            ids: collect_ids(args, "rm")?,
        }),
        "clear" => parse_clear(args),
        "show" => {
            let mut ids = collect_ids(args, "show")?;
            if ids.len() != 1 {
                return Err(AppError::usage("show takes exactly one id"));
            }
            Ok(Command::Show { id: ids.remove(0) })
        }
        "stats" => {
            reject_extra(args)?;
            Ok(Command::Stats)
        }
        "help" | "-h" | "--help" => Ok(Command::Help),
        "version" | "--version" | "-V" => Ok(Command::Version),
        other => Err(AppError::usage(format!(
            "unknown command '{other}' (try 'taskctl help')"
        ))),
    }
}

fn collect_title(args: impl Iterator<Item = String>) -> Result<String> {
    let mut words = Vec::new();
    let mut literal = false;
    for arg in args {
        if !literal && arg == "--" {
            literal = true;
            continue;
        }
        words.push(arg);
    }
    let title = words.join(" ");
    let title = title.trim();
    if title.is_empty() {
        return Err(AppError::usage("add needs a title"));
    }
    Ok(title.to_string())
}

fn collect_ids(args: impl Iterator<Item = String>, command: &str) -> Result<Vec<u64>> {
    let mut ids = Vec::new();
    for arg in args {
        if arg == "--" {
            continue;
        }
        if arg.len() > 1 && arg.starts_with('-') {
            return Err(AppError::usage(format!(
                "{command}: unknown option '{arg}'"
            )));
        }
        let id = arg
            .parse::<u64>()
            .map_err(|_| AppError::usage(format!("{command}: '{arg}' is not a task id")))?;
        if id == 0 {
            return Err(AppError::usage(format!("{command}: task ids start at 1")));
        }
        ids.push(id);
    }
    if ids.is_empty() {
        return Err(AppError::usage(format!("{command} needs at least one id")));
    }
    Ok(ids)
}

fn parse_list(args: impl Iterator<Item = String>) -> Result<Command> {
    let mut all = false;
    let mut status = None;
    let mut args = args.peekable();

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-a" | "--all" => all = true,
            "-h" | "--help" => return Ok(Command::Help),
            "--status" => {
                let value = args
                    .next()
                    .ok_or_else(|| AppError::usage("--status needs a value (todo|done)"))?;
                status = Some(parse_status(&value)?);
            }
            other => match other.strip_prefix("--status=") {
                Some(value) => status = Some(parse_status(value)?),
                None => {
                    return Err(AppError::usage(format!("list: unknown option '{other}'")));
                }
            },
        }
    }

    Ok(Command::List { all, status })
}

fn parse_clear(args: impl Iterator<Item = String>) -> Result<Command> {
    let mut done = false;
    for arg in args {
        match arg.as_str() {
            "--done" | "-d" => done = true,
            "-h" | "--help" => return Ok(Command::Help),
            other => {
                return Err(AppError::usage(format!(
                    "clear: unknown option '{other}' (only --done is supported)"
                )));
            }
        }
    }
    if !done {
        return Err(AppError::usage(
            "clear needs --done (refusing to delete open tasks)",
        ));
    }
    Ok(Command::ClearDone)
}

fn reject_extra(mut args: impl Iterator<Item = String>) -> Result<()> {
    if let Some(arg) = args.next() {
        return Err(AppError::usage(format!("unexpected argument '{arg}'")));
    }
    Ok(())
}

fn parse_status(value: &str) -> Result<Status> {
    Status::parse(value)
        .ok_or_else(|| AppError::usage(format!("unknown status '{value}' (use todo or done)")))
}

/// Rounded `part / total` scaled to `scale`; `None` when there is nothing to
/// divide by.
fn scaled(part: usize, total: usize, scale: usize) -> Option<usize> {
    (part * scale + total / 2).checked_div(total)
}

/// `1 task` / `2 tasks`.
fn plural(count: usize, word: &str) -> String {
    if count == 1 {
        format!("1 {word}")
    } else {
        format!("{count} {word}s")
    }
}

/// Friendly status label for humans: `open` instead of `todo`.
fn status_word(status: Status) -> &'static str {
    match status {
        Status::Todo => "open",
        Status::Done => "done",
    }
}

/// Shorten `text` to at most `max` characters, keeping the ellipsis.
fn truncate(text: &str, max: usize, ellipsis: &str) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(ellipsis.chars().count());
    let mut out: String = text.chars().take(keep).collect();
    out.push_str(ellipsis);
    out
}

/// Shorten `text` from the left, so the end (for paths, the file name) stays.
fn truncate_left(text: &str, max: usize, ellipsis: &str) -> String {
    let length = text.chars().count();
    if length <= max {
        return text.to_string();
    }
    let keep = max.saturating_sub(ellipsis.chars().count());
    let mut out = ellipsis.to_string();
    out.extend(text.chars().skip(length - keep));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Options> {
        parse(args.iter().map(|arg| arg.to_string()).collect())
    }

    fn task(id: u64, status: Status, title: &str) -> Task {
        Task {
            id,
            status,
            created: 0,
            title: title.to_string(),
        }
    }

    #[test]
    fn no_arguments_open_the_dashboard() {
        assert_eq!(parse_args(&[]).unwrap().command, Command::Dashboard);
    }

    #[test]
    fn dashboard_has_short_aliases_and_takes_no_arguments() {
        for name in ["dashboard", "dash", "board"] {
            assert_eq!(parse_args(&[name]).unwrap().command, Command::Dashboard);
        }
        assert!(parse_args(&["dashboard", "extra"]).is_err());
    }

    #[test]
    fn file_flag_is_accepted_before_and_after_the_command() {
        for args in [
            vec!["--file", "x.tsv", "list"],
            vec!["list", "--file", "x.tsv"],
            vec!["list", "--file=x.tsv"],
        ] {
            let options = parse_args(&args).unwrap();
            assert_eq!(options.file, Some(PathBuf::from("x.tsv")));
            assert_eq!(
                options.command,
                Command::List {
                    all: false,
                    status: None
                }
            );
        }
    }

    #[test]
    fn no_color_flag_is_global() {
        assert!(parse_args(&["list", "--no-color"]).unwrap().no_color);
        assert!(!parse_args(&["list"]).unwrap().no_color);
    }

    #[test]
    fn add_joins_words_and_accepts_dashes_after_double_dash() {
        assert_eq!(
            parse_args(&["add", "Buy", "milk"]).unwrap().command,
            Command::Add {
                title: "Buy milk".to_string()
            }
        );
        assert_eq!(
            parse_args(&["add", "--", "-weird", "title"])
                .unwrap()
                .command,
            Command::Add {
                title: "-weird title".to_string()
            }
        );
    }

    #[test]
    fn add_requires_a_title() {
        let error = parse_args(&["add"]).unwrap_err();
        assert_eq!(error.exit_code(), 2);
    }

    #[test]
    fn list_understands_filters() {
        assert_eq!(
            parse_args(&["list", "--status", "done"]).unwrap().command,
            Command::List {
                all: false,
                status: Some(Status::Done)
            }
        );
        assert_eq!(
            parse_args(&["list", "--all"]).unwrap().command,
            Command::List {
                all: true,
                status: None
            }
        );
        assert_eq!(
            parse_args(&["list", "--status=later"])
                .unwrap_err()
                .exit_code(),
            2
        );
    }

    #[test]
    fn ids_must_be_positive_numbers() {
        assert_eq!(
            parse_args(&["done", "1", "2"]).unwrap().command,
            Command::SetStatus {
                ids: vec![1, 2],
                status: Status::Done
            }
        );
        assert!(parse_args(&["done", "0"]).is_err());
        assert!(parse_args(&["done", "abc"]).is_err());
        assert!(parse_args(&["done"]).is_err());
    }

    #[test]
    fn show_takes_exactly_one_id() {
        assert!(parse_args(&["show", "1", "2"]).is_err());
        assert_eq!(
            parse_args(&["show", "4"]).unwrap().command,
            Command::Show { id: 4 }
        );
    }

    #[test]
    fn clear_requires_the_done_flag() {
        assert_eq!(parse_args(&["clear"]).unwrap_err().exit_code(), 2);
        assert_eq!(
            parse_args(&["clear", "--done"]).unwrap().command,
            Command::ClearDone
        );
    }

    #[test]
    fn unknown_commands_are_usage_errors() {
        assert_eq!(parse_args(&["frobnicate"]).unwrap_err().exit_code(), 2);
    }

    #[test]
    fn list_shows_glyphs_ids_titles_and_a_summary() {
        let ui = Ui::plain();
        let open = task(1, Status::Todo, "open task");
        let done = task(2, Status::Done, "done task");
        let mut out = String::new();
        render_list(&mut out, &[&open, &done], &ui, (1, 1));

        assert!(out.starts_with("  TASKS (2)\n"), "{out}");
        assert!(out.contains("[ ]"), "{out}");
        assert!(out.contains("[x]"), "{out}");
        assert!(out.contains("1970-01-01"), "{out}");
        assert!(out.contains("open task"), "{out}");
        assert!(out.ends_with("1 open, 1 done\n"), "{out}");
    }

    #[test]
    fn list_truncates_long_titles() {
        let ui = Ui::plain();
        let long = task(1, Status::Todo, &"x".repeat(80));
        let mut out = String::new();
        render_list(&mut out, &[&long], &ui, (1, 0));
        assert!(out.contains("..."), "{out}");
        assert!(!out.contains(&"x".repeat(MAX_TITLE + 1)), "{out}");
    }

    #[test]
    fn empty_lists_explain_themselves() {
        let ui = Ui::plain();

        let mut fresh = String::new();
        render_list(&mut fresh, &[], &ui, (0, 0));
        assert!(fresh.contains("no tasks yet"), "{fresh}");

        let mut filtered = String::new();
        render_list(&mut filtered, &[], &ui, (3, 1));
        assert!(filtered.contains("no tasks match"), "{filtered}");
    }

    #[test]
    fn dashboard_draws_panels_counts_and_tasks() {
        let ui = Ui::plain();
        let tasks = vec![
            task(1, Status::Todo, "Buy milk"),
            task(2, Status::Done, "Ship the release"),
        ];
        let mut out = String::new();
        render_dashboard(&mut out, &tasks, &ui, (1, 1));

        assert!(out.starts_with("  +- taskctl "), "{out}");
        assert!(out.contains("OPEN"), "{out}");
        assert!(out.contains("DONE"), "{out}");
        assert!(out.contains("Buy milk"), "{out}");
        assert!(out.contains("Ship the release"), "{out}");
        assert!(out.contains("1 open | 1 done"), "{out}");
        assert!(out.contains("list --all"), "{out}");
        assert!(out.is_ascii(), "{out}");
        for line in out.lines() {
            assert_eq!(
                line.chars().count(),
                DASH_WIDTH + 4,
                "misaligned line: {line:?}"
            );
        }
    }

    #[test]
    fn dashboard_uses_rounded_borders_and_an_empty_state() {
        let ui = Ui::new(true, true);
        let mut out = String::new();
        render_dashboard(&mut out, &[], &ui, (0, 0));

        assert!(out.contains('╭'), "{out}");
        assert!(out.contains('╰'), "{out}");
        assert!(out.contains("nothing here"), "{out}");
        assert!(out.contains("0 open · 0 done"), "{out}");
    }

    #[test]
    fn dashboard_unicode_lines_are_the_same_width() {
        let ui = Ui::new(false, true);
        let tasks = vec![
            task(1, Status::Todo, "Buy milk"),
            task(2, Status::Done, "Ship the release"),
        ];
        let mut out = String::new();
        render_dashboard(&mut out, &tasks, &ui, (1, 1));

        assert!(out.contains('╭'), "{out}");
        for line in out.lines() {
            assert_eq!(
                line.chars().count(),
                DASH_WIDTH + 4,
                "misaligned line: {line:?}"
            );
        }
    }

    #[test]
    fn panels_are_the_same_width_in_both_modes() {
        for ui in [Ui::plain(), Ui::new(false, true)] {
            let out = panel(
                &ui,
                "STATS",
                &[
                    PanelRow::Line("file     x".to_string(), "file     x".to_string()),
                    PanelRow::Rule,
                    PanelRow::Line("open     1".to_string(), "open     1".to_string()),
                ],
            );
            for line in out.lines() {
                assert_eq!(
                    line.chars().count(),
                    DASH_WIDTH + 4,
                    "misaligned line: {line:?}"
                );
            }
        }
    }

    #[test]
    fn dashboard_summarises_overflow() {
        let ui = Ui::plain();
        let tasks: Vec<Task> = (1..=9).map(|id| task(id, Status::Todo, "a task")).collect();
        let mut out = String::new();
        render_dashboard(&mut out, &tasks, &ui, (9, 0));

        assert!(out.contains("+3 more"), "{out}");
    }

    #[test]
    fn dashboard_shortens_long_titles_to_fit_the_panel() {
        let ui = Ui::plain();
        let tasks = vec![task(1, Status::Todo, &"long ".repeat(40))];
        let mut out = String::new();
        render_dashboard(&mut out, &tasks, &ui, (1, 0));

        assert!(out.contains("..."), "{out}");
        for line in out.lines() {
            assert!(line.chars().count() <= DASH_WIDTH + 4, "{line:?}");
        }
    }

    #[test]
    fn colour_only_appears_when_enabled() {
        let fancy = Ui::new(true, true);
        let mut out = String::new();
        render_list(&mut out, &[&task(1, Status::Todo, "x")], &fancy, (1, 0));
        assert!(out.contains('\u{1b}'), "expected ANSI codes in {out:?}");
        assert!(out.contains('○'), "{out}");
    }

    #[test]
    fn truncate_counts_characters_not_bytes() {
        assert_eq!(truncate("héllo", 10, "…"), "héllo");
        assert_eq!(truncate("héllo", 4, "…"), "hél…");
        assert_eq!(truncate("abcdef", 5, "..."), "ab...");
    }

    #[test]
    fn control_characters_never_reach_the_terminal() {
        assert_eq!(clean("ok\u{1b}[31mred"), "ok [31mred");
        assert_eq!(clean("two\nlines"), "two lines");
        assert!(!clean("tab\there").contains('\t'));
        // Rendering a hostile title stays plain and keeps the task on one row.
        let ui = Ui::plain();
        let task = task(1, Status::Todo, "evil\u{1b}[2Jtitle");
        let tasks = [&task];
        let mut out = String::new();
        render_list(&mut out, &tasks, &ui, (1, 0));
        assert!(!out.contains('\u{1b}'), "{out:?}");
        let row = out
            .lines()
            .find(|line| line.contains("evil"))
            .expect("task row missing");
        assert!(row.contains("evil [2Jtitle"), "{row:?}");
    }

    #[test]
    fn truncate_left_keeps_the_end() {
        assert_eq!(truncate_left("short", 10, "…"), "short");
        assert_eq!(
            truncate_left("C:\\very\\long\\path.tsv", 10, "…"),
            "…\\path.tsv"
        );
        assert_eq!(truncate_left("abcdef", 5, "..."), "...ef");
    }

    #[test]
    fn plurals_are_well_formed() {
        assert_eq!(plural(1, "task"), "1 task");
        assert_eq!(plural(0, "task"), "0 tasks");
        assert_eq!(plural(2, "finished task"), "2 finished tasks");
    }
}
