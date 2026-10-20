//! A Unix terminal: termios raw mode on stdin, VT sequences parsed from stdin, size from ioctl.

use super::{Event, Terminal, parse_input};
use std::collections::VecDeque;
use std::io::{self, Write as _};
use std::time::Duration;

/// The terminal window's size (columns, rows), when stdout is a terminal.
pub fn size() -> Option<(usize, usize)> {
    // SAFETY: a read-only ioctl on this process's stdout; `ws` is plain data the call fills in.
    let ws = unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ as _, &raw mut ws) != 0 {
            return None;
        }
        ws
    };
    Some((usize::from(ws.ws_col), usize::from(ws.ws_row)))
}

/// Stdin in raw mode: no line buffering, echo or signal keys (Ctrl+C is read as a key), and a
/// read that gives up after a tenth of a second so the loop can notice a resize. The previous
/// settings come back when this is dropped.
pub struct Console {
    saved: libc::termios,
    pending: VecDeque<super::Key>,
}

impl Console {
    pub fn open() -> io::Result<Self> {
        // SAFETY: termios is plain data; tcgetattr fills it in on success.
        let saved = unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &raw mut t) != 0 {
                return Err(io::Error::last_os_error());
            }
            t
        };
        let mut raw = saved;
        raw.c_iflag &=
            !(libc::ICRNL | libc::INLCR | libc::IXON | libc::BRKINT | libc::ISTRIP | libc::INPCK);
        raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
        raw.c_cc[libc::VMIN] = 0;
        raw.c_cc[libc::VTIME] = 1;
        // SAFETY: `raw` is a valid termios.
        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw const raw) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Console {
            saved,
            pending: VecDeque::new(),
        })
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: `saved` is the termios `open` read.
        unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw const self.saved) };
    }
}

impl Terminal for Console {
    fn size(&mut self) -> Option<(usize, usize)> {
        size()
    }

    /// The wait is the terminal's own read timeout (a tenth of a second), whatever `_timeout` says.
    fn next_event(&mut self, _timeout: Duration) -> io::Result<Event> {
        if let Some(k) = self.pending.pop_front() {
            return Ok(Event::Key(k));
        }
        let mut buf = [0u8; 64];
        // SAFETY: reads at most `buf.len()` bytes into `buf`.
        let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted {
                Ok(Event::Idle)
            } else {
                Err(e)
            };
        }
        let n = usize::try_from(n).unwrap_or(0);
        self.pending.extend(parse_input(&buf[..n]));
        Ok(self.pending.pop_front().map_or(Event::Idle, Event::Key))
    }

    fn write(&mut self, s: &str) -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(s.as_bytes())?;
        out.flush()
    }
}
