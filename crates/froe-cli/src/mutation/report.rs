//! A result stream losing its reader cannot undo a completed operation.
//! Keep normal pipe behaviour until the caller has the actual outcome.

use std::io::{self, Write};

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
        #[cfg(unix)]
        let result =
            crate::progress::without_sigpipe_on(libc::STDOUT_FILENO, || completed_line(args));
        #[cfg(not(unix))]
        let result = completed_line(args);
        if let Err(error) = result {
            diagnostic(format_args!(
                "froe: warning: {receipt}. Could not write the result to stdout ({error}). Check the repository before retrying."
            ));
            *self = Self::Closed;
        }
    }
}

// The JSON outcome can be much larger than a line of terminal output. Stream
// it with a fixed-size buffer to batch formatting fragments. This buffer has
// no flushing destructor: any unwritten bytes are discarded on error.
const REPORT_BUFFER_SIZE: usize = 8 * 1024;

struct LineBuffer<W> {
    out: W,
    bytes: [u8; REPORT_BUFFER_SIZE],
    used: usize,
}

impl<W: Write> Write for LineBuffer<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.used == self.bytes.len() {
            self.flush()?;
        }
        if self.used == 0 && bytes.len() >= self.bytes.len() {
            return self.out.write(bytes);
        }
        let length = bytes.len().min(self.bytes.len() - self.used);
        self.bytes[self.used..self.used + length].copy_from_slice(&bytes[..length]);
        self.used += length;
        Ok(length)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.write_all(&self.bytes[..self.used])?;
        self.used = 0;
        self.out.flush()
    }
}

fn write_line(out: impl Write, args: std::fmt::Arguments<'_>) -> io::Result<()> {
    let mut buffer = LineBuffer {
        out,
        bytes: [0; REPORT_BUFFER_SIZE],
        used: 0,
    };
    writeln!(buffer, "{args}")?;
    buffer.flush()
}

#[cfg(unix)]
fn completed_line(args: std::fmt::Arguments<'_>) -> io::Result<()> {
    use std::os::fd::AsRawFd as _;

    // Keep the global stdout lock, but write directly to the descriptor.
    // Rust's line-buffered stdout can retain fragments after a write fails
    // and retry at process shutdown, after the SIGPIPE guard is gone.
    struct RawStdout(io::StdoutLock<'static>);

    impl Write for RawStdout {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            // SAFETY: the locked stdout descriptor is borrowed for the call
            // and the bytes remain valid for their entire length.
            let written =
                unsafe { libc::write(self.0.as_raw_fd(), bytes.as_ptr().cast(), bytes.len()) };
            if written < 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(written as usize)
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut stdout = io::stdout().lock();
    stdout.flush()?;
    write_line(RawStdout(stdout), args)
}

#[cfg(windows)]
fn completed_line(args: std::fmt::Arguments<'_>) -> io::Result<()> {
    use std::io::IsTerminal as _;
    use std::os::windows::io::AsHandle as _;

    let mut stdout = io::stdout().lock();
    if stdout.is_terminal() {
        // Rust's console writer converts UTF-8 to the Windows console API.
        // Formatting directly through it keeps each string fragment valid UTF-8.
        writeln!(stdout, "{args}")?;
        return stdout.flush();
    }
    stdout.flush()?;
    let file = std::fs::File::from(stdout.as_handle().try_clone_to_owned()?);
    write_line(file, args)
}

#[cfg(not(any(unix, windows)))]
fn completed_line(args: std::fmt::Arguments<'_>) -> io::Result<()> {
    write_line(io::stdout().lock(), args)
}

pub(crate) fn diagnostic(args: std::fmt::Arguments<'_>) {
    crate::progress::without_sigpipe(|| {
        let _ = writeln!(io::stderr().lock(), "{args}");
    });
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fmt;

    use super::*;

    const CHUNK: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    const REPEATS: usize = 64 * 1024 * 1024 / CHUNK.len() + 1;

    struct LargeReport<'a>(&'a Cell<usize>);

    impl fmt::Display for LargeReport<'_> {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            for _ in 0..REPEATS {
                formatter.write_str(CHUNK)?;
            }
            // The destination has already seen the report, except for at
            // most the final bounded buffer. Formatting never owns the line.
            assert!(self.0.get() >= REPEATS * CHUNK.len() - REPORT_BUFFER_SIZE);
            Ok(())
        }
    }

    struct CountWrites<'a>(&'a Cell<usize>);

    impl Write for CountWrites<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            assert!(bytes.len() <= REPORT_BUFFER_SIZE);
            self.0.set(self.0.get() + bytes.len());
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_large_completed_report_streams_during_formatting() {
        let written = Cell::new(0);
        write_line(
            CountWrites(&written),
            format_args!("{}", LargeReport(&written)),
        )
        .expect("write report");
        assert_eq!(written.get(), REPEATS * CHUNK.len() + 1);
        let mut output = Vec::new();
        write_line(&mut output, format_args!("{}: {}", 42, "é\nvalue")).expect("write report");
        assert_eq!(output, "42: é\nvalue\n".as_bytes());
    }

    struct FailAfterPartial<'a>(&'a Cell<usize>);

    impl Write for FailAfterPartial<'_> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let calls = self.0.get();
            self.0.set(calls + 1);
            match calls {
                0 => Ok(bytes.len().min(3)),
                1 => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
                _ => panic!("tried writing again after the failure"),
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            panic!("tried flushing after the failure")
        }
    }

    #[test]
    fn a_failed_partial_write_discards_the_buffer_without_retrying() {
        let calls = Cell::new(0);
        let error = write_line(FailAfterPartial(&calls), format_args!("short line"))
            .expect_err("failed final flush");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(calls.get(), 2);
        calls.set(0);
        let written = Cell::new(0);
        let error = write_line(
            FailAfterPartial(&calls),
            format_args!("{}", LargeReport(&written)),
        )
        .expect_err("failed during formatting");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(calls.get(), 2);
    }
}
