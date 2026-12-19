//! A result stream losing its reader cannot undo a completed operation.
//! Keep normal pipe behaviour until the caller has the actual outcome.

use std::io::{self, Write as _};

pub(crate) enum Report {
    Preview,
    /// An interactive plan when stdout is reserved for the JSON result.
    Prompt,
    Completed(String),
    Closed,
}

impl Report {
    /// Only use Completed after publication and archive finalization. Include the
    /// revision or other receipt so a failed pipe doesn't invite a retry.
    pub(crate) fn line(&mut self, args: std::fmt::Arguments<'_>) {
        let receipt = match self {
            Self::Preview => return println!("{args}"),
            Self::Prompt => return eprintln!("{args}"),
            Self::Closed => return,
            Self::Completed(receipt) => receipt,
        };
        // Send the newline in the same write. If a formatting fragment
        // were buffered before EPIPE, the process-wide stdout writer
        // would retry it at shutdown after the signal guard had gone.
        let line = format!("{args}\n");
        let write = || io::stdout().lock().write_all(line.as_bytes());
        #[cfg(unix)]
        let result = crate::progress::without_sigpipe_on(libc::STDOUT_FILENO, write);
        #[cfg(not(unix))]
        let result = write();
        if let Err(error) = result {
            diagnostic(format_args!(
                "froe: warning: {receipt}. Could not write the result to stdout ({error}). Check the repository before retrying."
            ));
            *self = Self::Closed;
        }
    }
}

pub(crate) fn diagnostic(args: std::fmt::Arguments<'_>) {
    crate::progress::without_sigpipe(|| {
        let _ = writeln!(io::stderr().lock(), "{args}");
    });
}
