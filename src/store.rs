//! Loading and saving tasks.
//!
//! The file is a small, line-oriented text format that is safe to edit by
//! hand:
//!
//! ```text
//! # taskctl tasks v1
//! # next_id 3
//! 1<TAB>todo<TAB>1700000000<TAB>Buy milk
//! 2<TAB>done<TAB>1700000100<TAB>Ship the release
//! ```
//!
//! Fields are separated by tabs. Titles escape `\`, tab, newline and carriage
//! return so one task always occupies exactly one line. Saves are atomic: the
//! new content is written to `<file>.tmp`, flushed, then renamed over the old
//! file, so a crash can never leave a half-written task list.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::error::{AppError, Result};
use crate::task::{Status, Task};

const HEADER: &str = "# taskctl tasks v1";
const NEXT_ID_PREFIX: &str = "# next_id ";

/// In-memory view of the task file.
#[derive(Debug)]
pub struct Store {
    path: PathBuf,
    tasks: Vec<Task>,
    next_id: u64,
    /// Advisory lock held while a mutation is in progress; dropping it releases
    /// the lock. `None` for read-only opens.
    _lock: Option<fs::File>,
}

impl Store {
    /// Open a task file for reading, creating the in-memory store.
    ///
    /// A missing file is not an error; it simply means "no tasks yet".
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let mut store = Store {
            path,
            tasks: Vec::new(),
            next_id: 1,
            _lock: None,
        };
        store.load()?;
        Ok(store)
    }

    /// Open a task file with an exclusive advisory lock held until the store is
    /// dropped. Used by every command that writes, so two `taskctl` processes
    /// cannot silently lose each other's update.
    pub fn open_locked(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let lock = acquire_lock(&path)?;
        let mut store = Store {
            path,
            tasks: Vec::new(),
            next_id: 1,
            _lock: Some(lock),
        };
        store.load()?;
        Ok(store)
    }

    /// Where the tasks are stored.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// All tasks, ordered by id.
    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    /// Look up one task.
    pub fn get(&self, id: u64) -> Option<&Task> {
        self.tasks.iter().find(|task| task.id == id)
    }

    /// Look up one task or fail with [`AppError::NotFound`].
    pub fn require(&self, id: u64) -> Result<&Task> {
        self.get(id).ok_or(AppError::NotFound { id })
    }

    /// Append a task and return its new id.
    pub fn add(&mut self, title: String) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.tasks.push(Task::new(id, title));
        id
    }

    /// Change a task's status.
    pub fn set_status(&mut self, id: u64, status: Status) -> Result<()> {
        let task = self
            .tasks
            .iter_mut()
            .find(|task| task.id == id)
            .ok_or(AppError::NotFound { id })?;
        task.status = status;
        Ok(())
    }

    /// Remove one task and return it.
    pub fn remove(&mut self, id: u64) -> Result<Task> {
        let index = self
            .tasks
            .iter()
            .position(|task| task.id == id)
            .ok_or(AppError::NotFound { id })?;
        Ok(self.tasks.remove(index))
    }

    /// Remove every task with the given status; returns how many were removed.
    pub fn clear(&mut self, status: Status) -> usize {
        let before = self.tasks.len();
        self.tasks.retain(|task| task.status != status);
        before - self.tasks.len()
    }

    /// Count `(todo, done)` tasks.
    pub fn counts(&self) -> (usize, usize) {
        let done = self
            .tasks
            .iter()
            .filter(|task| task.status == Status::Done)
            .count();
        (self.tasks.len() - done, done)
    }

    /// Write the task file atomically.
    pub fn save(&self) -> Result<()> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|source| AppError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }

        let mut content = String::from(HEADER);
        content.push('\n');
        content.push_str(&format!("{NEXT_ID_PREFIX}{}\n", self.next_id));
        for task in &self.tasks {
            content.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                task.id,
                task.status.as_str(),
                task.created,
                escape(&task.title)
            ));
        }

        let temp = temp_path(&self.path);
        let write = || -> std::io::Result<()> {
            // Drop a stale temp file from an earlier crash, then create a fresh
            // one with `create_new`. That refuses to follow a planted symlink,
            // so the save can never be tricked into writing somewhere else.
            let _ = fs::remove_file(&temp);
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            restrict_permissions(&file)
        };
        write().map_err(|source| {
            let _ = fs::remove_file(&temp);
            AppError::Io {
                path: temp.clone(),
                source,
            }
        })?;

        fs::rename(&temp, &self.path).map_err(|source| {
            let _ = fs::remove_file(&temp);
            AppError::Io {
                path: self.path.clone(),
                source,
            }
        })
    }

    fn load(&mut self) -> Result<()> {
        let content = match fs::read_to_string(&self.path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(source) => {
                return Err(AppError::Io {
                    path: self.path.clone(),
                    source,
                });
            }
        };

        let mut tasks = Vec::new();
        let mut persisted_next_id = None;
        for (index, raw) in content.lines().enumerate() {
            let line_number = index + 1;
            let line = raw.trim_end_matches('\r');
            if line.trim().is_empty() {
                continue;
            }
            if let Some(value) = line.strip_prefix('#') {
                if let Some(value) = value.trim().strip_prefix("next_id ") {
                    persisted_next_id = value.trim().parse::<u64>().ok();
                }
                continue;
            }

            let mut fields = line.splitn(4, '\t');
            let id = fields.next().and_then(|value| value.parse::<u64>().ok());
            let status = fields.next().and_then(Status::parse);
            let created = fields.next().and_then(|value| value.parse::<u64>().ok());
            let title = fields.next().map(unescape);

            let corrupt = |message: &str| AppError::Corrupt {
                path: self.path.clone(),
                line: line_number,
                message: message.to_string(),
            };

            let (Some(id), Some(status), Some(created), Some(title)) = (id, status, created, title)
            else {
                return Err(corrupt("expected <id>\\t<status>\\t<created>\\t<title>"));
            };
            let title = title.map_err(|message| corrupt(&message))?;
            if id == 0 {
                return Err(corrupt("task ids start at 1"));
            }
            if title.trim().is_empty() {
                return Err(corrupt("task title is empty"));
            }
            tasks.push(Task {
                id,
                status,
                created,
                title,
            });
        }

        tasks.sort_by_key(|task| task.id);
        if tasks.windows(2).any(|pair| pair[0].id == pair[1].id) {
            return Err(AppError::Corrupt {
                path: self.path.clone(),
                line: 0,
                message: "duplicate task id".to_string(),
            });
        }

        // The persisted counter keeps ids unique even if the highest task was
        // deleted; the file contents are still the lower bound, in case the
        // file was edited by hand.
        let highest = tasks
            .iter()
            .map(|task| task.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        self.next_id = persisted_next_id.unwrap_or(1).max(highest);
        self.tasks = tasks;
        Ok(())
    }
}

/// Escape a title so it fits on a single tab-separated line.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

/// Reverse of [`escape`].
fn unescape(text: &str) -> std::result::Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => return Err(format!("unknown escape sequence \\{other}")),
            None => return Err("title ends with a lone backslash".to_string()),
        }
    }
    Ok(out)
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    PathBuf::from(name)
}

fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    PathBuf::from(name)
}

/// Take an exclusive advisory lock on `<file>.lock`, creating the directory and
/// the lock file if needed. The OS releases it when the returned handle is
/// dropped (Unix `flock`, Windows `LockFileEx`), so there is no stale state to
/// clean up after a crash.
fn acquire_lock(path: &Path) -> Result<fs::File> {
    let lock_path = lock_path(path);
    if let Some(parent) = lock_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|source| AppError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|source| AppError::Io {
            path: lock_path.clone(),
            source,
        })?;
    file.lock().map_err(|source| AppError::Io {
        path: lock_path,
        source,
    })?;
    Ok(file)
}

/// Keep the task file private on Unix: `0600`, owner read/write only.
///
/// Windows inherits the ACL of the directory, so there is nothing extra to do.
#[cfg(unix)]
fn restrict_permissions(file: &fs::File) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    file.set_permissions(fs::Permissions::from_mode(0o600))
}

/// No-op off Unix; Windows inherits the directory ACL.
#[cfg(not(unix))]
fn restrict_permissions(_file: &fs::File) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new() -> Self {
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "taskctl-unit-{}-{}-{}",
                std::process::id(),
                id,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir_all(&path).unwrap();
            TempDir { path }
        }

        fn file(&self) -> PathBuf {
            self.path.join("nested").join("tasks.tsv")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn escape_and_unescape_round_trip() {
        let text = "back\\slash\ttab\nnewline\rreturn unicode ✓";
        assert_eq!(unescape(&escape(text)).unwrap(), text);
    }

    #[test]
    fn unknown_escape_is_rejected() {
        assert!(unescape("bad \\q").is_err());
        assert!(unescape("dangling \\").is_err());
    }

    #[test]
    fn missing_file_is_an_empty_store() {
        let dir = TempDir::new();
        let store = Store::open(dir.file()).unwrap();
        assert!(store.tasks().is_empty());
        assert_eq!(store.counts(), (0, 0));
    }

    #[test]
    fn read_only_open_does_not_touch_a_lock_file() {
        let dir = TempDir::new();
        let _store = Store::open(dir.file()).unwrap();
        assert!(!lock_path(&dir.file()).exists());
    }

    #[test]
    fn writers_hold_an_exclusive_lock_until_dropped() {
        let dir = TempDir::new();
        let store = Store::open_locked(dir.file()).unwrap();
        let lock = lock_path(&dir.file());
        assert!(lock.exists());

        let contender = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&lock)
            .unwrap();
        assert!(
            contender.try_lock().is_err(),
            "a second writer must not get the lock"
        );

        drop(store);
        assert!(
            contender.try_lock().is_ok(),
            "the lock must be released on drop"
        );
    }

    #[test]
    fn save_and_reload_preserves_everything() {
        let dir = TempDir::new();
        let mut store = Store::open(dir.file()).unwrap();
        let first = store.add("first\ttabbed".to_string());
        let second = store.add("second".to_string());
        store.set_status(second, Status::Done).unwrap();
        store.save().unwrap();

        let reloaded = Store::open(dir.file()).unwrap();
        assert_eq!(reloaded.tasks().len(), 2);
        assert_eq!(reloaded.get(first).unwrap().title, "first\ttabbed");
        assert_eq!(reloaded.get(second).unwrap().status, Status::Done);
        assert_eq!(reloaded.counts(), (1, 1));
    }

    #[test]
    fn save_replaces_a_stale_temp_file() {
        let dir = TempDir::new();
        let mut store = Store::open(dir.file()).unwrap();
        store.add("kept".to_string());

        // Simulate a crash that left the temp file behind.
        fs::create_dir_all(dir.file().parent().unwrap()).unwrap();
        fs::write(temp_path(&dir.file()), "garbage").unwrap();

        store.save().unwrap();
        assert!(!temp_path(&dir.file()).exists());

        let reloaded = Store::open(dir.file()).unwrap();
        assert_eq!(reloaded.tasks().len(), 1);
        assert_eq!(reloaded.tasks()[0].title, "kept");
    }

    #[cfg(unix)]
    #[test]
    fn task_file_is_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new();
        let mut store = Store::open(dir.file()).unwrap();
        store.add("secret".to_string());
        store.save().unwrap();

        let mode = fs::metadata(dir.file()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "mode was {:o}", mode & 0o777);
    }

    #[test]
    fn ids_are_never_reused_after_removal() {
        let dir = TempDir::new();
        let mut store = Store::open(dir.file()).unwrap();
        store.add("one".to_string());
        store.add("two".to_string());
        store.remove(2).unwrap();
        store.save().unwrap();

        let mut reloaded = Store::open(dir.file()).unwrap();
        assert_eq!(reloaded.add("three".to_string()), 3);
    }

    #[test]
    fn clear_removes_only_the_requested_status() {
        let dir = TempDir::new();
        let mut store = Store::open(dir.file()).unwrap();
        store.add("open".to_string());
        let done = store.add("finished".to_string());
        store.set_status(done, Status::Done).unwrap();

        assert_eq!(store.clear(Status::Done), 1);
        assert_eq!(store.counts(), (1, 0));
    }

    #[test]
    fn corrupt_lines_are_reported_with_a_line_number() {
        let dir = TempDir::new();
        let path = dir.file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "# header\n1\ttodo\t1700000000\tok\nnot-a-task\n").unwrap();

        let error = Store::open(path).unwrap_err();
        assert!(error.to_string().contains("line 3"), "{error}");
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let dir = TempDir::new();
        let path = dir.file();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "1\ttodo\t1700000000\ta\n1\ttodo\t1700000001\tb\n").unwrap();

        let error = Store::open(path).unwrap_err();
        assert!(error.to_string().contains("duplicate task id"), "{error}");
    }
}
