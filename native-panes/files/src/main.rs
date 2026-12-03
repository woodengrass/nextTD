mod actions;
#[cfg(test)]
mod actions_tests;
mod ansi_output;
mod controller;
mod data;
mod desktop_ui;
#[path = "../../../native-common/logical_path.rs"]
mod logical_path;
mod terminal;
#[cfg(test)]
mod test_dirs;
mod ui;

use controller::{Controller, Effect};
use crossterm::event;
use std::{env, io, path::PathBuf, sync::mpsc};

fn main() -> io::Result<()> {
    let (requested, label) = match (env::args_os().nth(1), env::var_os("TDNEXT_DIRECTORY")) {
        (Some(arg), _) => (PathBuf::from(arg), None),
        (None, Some(dir)) => (
            PathBuf::from(dir),
            env::var_os("TDNEXT_LOGICAL_DIRECTORY").map(PathBuf::from),
        ),
        (None, None) => (PathBuf::from("."), None),
    };
    let mut app = Controller::open(logical_path::absolute(&requested)?, label)?;
    let closing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    for signal in [libc::SIGTERM, libc::SIGHUP] {
        signal_hook::flag::register(signal, closing.clone())?;
    }
    terminal::with_screen(|screen, tty| {
        // crossterm can loop inside read on a hung-up PTY. Keep the UI thread
        // interruptible, and request only one event so an editor owns its input.
        let (request, requests) = mpsc::channel();
        let (send, events) = mpsc::channel();
        std::thread::spawn(move || {
            while requests.recv().is_ok() {
                if send.send(event::read()).is_err() {
                    break;
                }
            }
        });
        let request_event = || {
            request
                .send(())
                .map_err(|_| io::Error::other("Files input reader stopped"))
        };
        let size = screen.size()?;
        app.resize(size.width, size.height);
        request_event()?;
        loop {
            if closing.load(std::sync::atomic::Ordering::Relaxed) || terminal::hung_up(tty)? {
                break;
            }
            app.poll();
            if app.needs_redraw() {
                screen.draw(|frame| {
                    let size = frame.area();
                    app.resize(size.width, size.height);
                    ui::draw(frame, &app.ui);
                })?;
                app.finish_redraw();
            }
            let tick = std::time::Duration::from_millis(100);
            let wait = app.timeout().map_or(tick, |timeout| tick.min(timeout));
            let input = match events.recv_timeout(wait) {
                Ok(input) => input?,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::other("Files input reader stopped"));
                }
            };
            let size = screen.size()?;
            match app.handle(input, size.width, size.height) {
                Effect::None => {}
                Effect::Quit => break,
                Effect::Edit(mut command, path) => {
                    let status = terminal::edit(screen, &mut command)?;
                    app.after_edit(path, status);
                }
            }
            request_event()?;
        }
        Ok(())
    })
}
