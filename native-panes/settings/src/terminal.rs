use std::io::{self, Stdout, Write};

use crossterm::{
    cursor::Show,
    event::{DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::{Backend, ClearType, CrosstermBackend, WindowSize},
    buffer::Cell,
    layout::{Position, Size},
};

pub type Screen = Terminal<SettingsBackend>;

pub struct SettingsBackend {
    inner: CrosstermBackend<AnsiOutput>,
    frame_changed: bool,
}

impl Backend for SettingsBackend {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, cells: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut cells = cells.peekable();
        // Crossterm writes color resets even for an empty Ratatui diff.
        self.frame_changed = cells.peek().is_some();
        if self.frame_changed {
            self.inner.draw(cells)?;
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        if self.frame_changed {
            self.inner.hide_cursor()?;
        }
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.inner.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.inner.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.inner.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.inner.clear()
    }

    fn clear_region(&mut self, region: ClearType) -> io::Result<()> {
        self.inner.clear_region(region)
    }

    fn size(&self) -> io::Result<Size> {
        self.inner.size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.inner.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        Backend::flush(&mut self.inner)
    }
}

pub fn hung_up() -> io::Result<bool> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let stdin = io::stdin();
    // Darwin reports PTY hangup only when polling for input.
    let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
    poll(&mut fds, Some(&Timespec::default()))?;
    Ok(fds[0]
        .revents()
        .intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL))
}

pub fn is_terminal_disconnect(error: &io::Error) -> bool {
    use rustix::io::Errno;
    error.kind() == io::ErrorKind::UnexpectedEof
        || error.raw_os_error().is_some_and(|code| {
            [Errno::IO, Errno::NOTTY, Errno::BADF].contains(&Errno::from_raw_os_error(code))
        })
}

struct AnsiOutput {
    stdout: Stdout,
    buffer: Vec<u8>,
}

impl Write for AnsiOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.buffer.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let result = self.flush_colors();
        self.buffer.clear();
        // A closed PTY returns EIO, including for ratatui's final ShowCursor.
        // There is no output destination left; the event loop observes POLLHUP.
        match result {
            Err(error) if error.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) => {
                Ok(())
            }
            other => other,
        }
    }
}

impl AnsiOutput {
    fn flush_colors(&mut self) -> io::Result<()> {
        let mut cursor = 0;
        while cursor < self.buffer.len() {
            let remaining = &self.buffer[cursor..];
            if remaining.starts_with(b"\x1b[")
                && let Some(end) = remaining[2..]
                    .iter()
                    .position(|byte| !(byte.is_ascii_digit() || *byte == b';'))
                && remaining[2 + end] == b'm'
            {
                let params = &remaining[2..2 + end];
                self.stdout.write_all(b"\x1b[")?;
                let mut parts = params.split(|byte| *byte == b';').peekable();
                let mut separator = false;
                while let Some(part) = parts.next() {
                    if separator {
                        self.stdout.write_all(b";")?;
                    }
                    separator = true;
                    if (part == b"38" || part == b"48") && parts.peek() == Some(&b"5".as_slice()) {
                        let mut lookahead = parts.clone();
                        lookahead.next();
                        if let Some(value) = lookahead.next()
                            && let Ok(number) = std::str::from_utf8(value)
                            && let Ok(color) = number.parse::<u8>()
                            && color < 16
                        {
                            parts.next();
                            parts.next();
                            let base = if part == b"38" { 30 } else { 40 };
                            let code = base + if color < 8 { color } else { color + 52 };
                            write!(self.stdout, "{code}")?;
                            continue;
                        }
                    }
                    self.stdout.write_all(part)?;
                }
                self.stdout.write_all(b"m")?;
                cursor += 3 + end;
            } else {
                self.stdout.write_all(&remaining[..1])?;
                cursor += 1;
            }
        }
        self.stdout.flush()
    }
}

struct Session;

impl Drop for Session {
    fn drop(&mut self) {
        if let Err(error) = execute!(
            io::stdout(),
            DisableFocusChange,
            DisableMouseCapture,
            Show,
            LeaveAlternateScreen
        ) {
            let _ = writeln!(io::stderr(), "Cannot restore terminal screen: {error}");
        }
        if let Err(error) = disable_raw_mode() {
            let _ = writeln!(io::stderr(), "Cannot restore terminal mode: {error}");
        }
    }
}

pub fn with_screen(run: impl FnOnce(&mut Screen) -> anyhow::Result<()>) -> anyhow::Result<()> {
    enable_raw_mode()?;
    let _session = Session;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableFocusChange
    )?;
    run(&mut Terminal::new(SettingsBackend {
        inner: CrosstermBackend::new(AnsiOutput {
            stdout: io::stdout(),
            buffer: Vec::new(),
        }),
        frame_changed: false,
    })?)
}
