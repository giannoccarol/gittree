use std::fmt;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Every failure GitTree reports. `Display` gives the text shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Input or repository state that does not allow the request.
    Rejected(String),
    /// A Git process that ended with a failure.
    Git { code: Option<i32>, message: String },
    /// A network command that stayed silent for too long.
    NetworkTimeout { command: String, seconds: u64 },
    /// A failure of the operating system: files, pipes, missing `git`.
    Io(String),
    /// Another error with the action that failed in front of it.
    Context { action: String, source: Box<Error> },
}

impl Error {
    pub fn rejected(message: impl Into<String>) -> Self {
        Self::Rejected(message.into())
    }

    pub fn context(self, action: impl Into<String>) -> Self {
        Self::Context {
            action: action.into(),
            source: Box::new(self),
        }
    }

    /// The original failure without the actions added by `context`.
    pub fn root(&self) -> &Error {
        match self {
            Self::Context { source, .. } => source.root(),
            other => other,
        }
    }

    /// Exit code of the Git process behind this error, if there was one.
    pub fn exit_code(&self) -> Option<i32> {
        match self.root() {
            Self::Git { code, .. } => *code,
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(message) | Self::Io(message) | Self::Git { message, .. } => {
                f.write_str(message)
            }
            Self::NetworkTimeout { command, seconds } => write!(
                f,
                "{command} stopped: the remote did not respond within {seconds} s. \
                 Check the connection and try again."
            ),
            Self::Context { action, source } => write!(f, "{action}: {source}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// Adds the failed action to the error of a `Result`.
pub trait ResultExt<T> {
    fn context(self, action: impl Into<String>) -> Result<T>;
}

impl<T> ResultExt<T> for Result<T> {
    fn context(self, action: impl Into<String>) -> Result<T> {
        self.map_err(|error| error.context(action))
    }
}
