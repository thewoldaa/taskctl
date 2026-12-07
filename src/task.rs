//! The task model.

use crate::time;

/// Whether a task is still open or already finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Not finished yet.
    Todo,
    /// Finished.
    Done,
}

impl Status {
    /// The text written to the task file and shown in the list.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Todo => "todo",
            Status::Done => "done",
        }
    }

    /// Parse the value stored in the task file.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "todo" => Some(Status::Todo),
            "done" => Some(Status::Done),
            _ => None,
        }
    }
}

/// A single task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    /// Stable identifier, assigned by the store and never reused.
    pub id: u64,
    /// Current state.
    pub status: Status,
    /// Creation time as seconds since the Unix epoch.
    pub created: u64,
    /// Human-readable text. Never empty.
    pub title: String,
}

impl Task {
    /// Create a new open task stamped with the current time.
    pub fn new(id: u64, title: String) -> Self {
        Task {
            id,
            status: Status::Todo,
            created: time::now_unix(),
            title,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_round_trips_through_text() {
        for status in [Status::Todo, Status::Done] {
            assert_eq!(Status::parse(status.as_str()), Some(status));
        }
        assert_eq!(Status::parse("later"), None);
    }

    #[test]
    fn new_tasks_start_open() {
        let task = Task::new(1, "write tests".to_string());
        assert_eq!(task.status, Status::Todo);
        assert!(task.created > 0);
    }
}
