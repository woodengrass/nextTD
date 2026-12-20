use crossterm::{event, terminal};
use std::{io, time::Duration};

pub fn initial_resize() -> io::Result<event::Event> {
    // A new PTY can be resized before crossterm installs its listener.
    // Sample the viewport once the listener is installed.
    event::poll(Duration::ZERO)?;
    let (width, height) = terminal::size()?;
    Ok(event::Event::Resize(width, height))
}
