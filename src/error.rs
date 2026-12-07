//! Error type shared by every module.

use std::fmt;
use std::io;
use std::path::PathBuf;

/// Every failure that can reach the user.
#[derive(Debug)]
pub enum AppError {
    /// Reading or writing a file failed.
    Io { path: PathBuf, source: io::Error },
    /// The task file exists but does not match the documented format.
    Corrupt {
        path: PathBuf,
        line: usize,
        message: String,
    },
    /// A command referenced an id that does not exist.
    NotFound { id: u64 },
    /// The command line was wrong.
    Usage(String),
}

/// Convenience alias used across the crate.
pub type Result<T> = std::result::Result<T, AppError>;

impl AppError {
    /// Build a command-line error.
    pub fn usage(message: impl Into<String>) -> Self {
        AppError::Usage(message.into())
    }

    /// Exit code for the process: `2` for usage mistakes, `1` otherwise.
    pub fn exit_code(&self) -> u8 {
        match self {
            AppError::Usage(_) => 2,
            _ => 1,
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::Io { path, source } => {
                write!(f, "cannot access {}: {source}", path.display())
            }
            AppError::Corrupt {
                path,
                line,
                message,
            } => write!(f, "{}: line {line}: {message}", path.display()),
            AppError::NotFound { id } => write!(f, "no task with id {id}"),
            AppError::Usage(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for AppError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            AppError::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_errors_exit_with_two() {
        assert_eq!(AppError::usage("boom").exit_code(), 2);
        assert_eq!(AppError::NotFound { id: 7 }.exit_code(), 1);
    }

    #[test]
    fn not_found_message_mentions_the_id() {
        assert_eq!(
            AppError::NotFound { id: 7 }.to_string(),
            "no task with id 7"
        );
    }
}
