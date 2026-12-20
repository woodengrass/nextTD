mod app;
mod back;
mod input;
mod preferences;
mod terminal;
#[path = "../../../native-common/terminal_input.rs"]
mod terminal_input;
mod ui;

use crossterm::event;
use std::time::Duration;

fn main() -> anyhow::Result<()> {
    let mut app = app::App::new()?;
    use signal_hook::{
        consts::{SIGHUP, SIGTERM},
        flag,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let stopping = Arc::new(AtomicBool::new(false));
    for signal in [SIGTERM, SIGHUP] {
        flag::register(signal, Arc::clone(&stopping))?;
    }
    let input_closed = Arc::new(AtomicBool::new(false));
    let result = terminal::with_screen(|screen| {
        use std::sync::mpsc::{RecvTimeoutError, sync_channel};
        let (tx, rx) = sync_channel(1);
        let closed = Arc::clone(&input_closed);
        // A disconnected tty can trap crossterm inside read(). Keep terminal
        // restoration on the main thread, independent of the input decoder.
        std::thread::spawn(move || {
            let mut event = terminal_input::initial_resize();
            loop {
                if event.as_ref().is_err_and(terminal::is_terminal_disconnect) {
                    closed.store(true, Ordering::Release);
                }
                let failed = event.is_err();
                if tx.send(event).is_err() || failed {
                    break;
                }
                event = event::read();
            }
        });
        let mut back = None;
        let mut targets = ui::Targets(Vec::new());
        let mut redraw = true;
        while !stopping.load(Ordering::Relaxed) && !input_closed.load(Ordering::Acquire) {
            if terminal::hung_up()? {
                break;
            }
            redraw |= app.poll(&mut back);
            if redraw {
                screen.draw(|frame| targets = ui::draw(frame, &mut app))?;
                redraw = false;
            }
            // Keep checking for hangup even if the decoder is stuck in read().
            // The timeout also services worker replies and Back completion.
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(event) => match input::handle(&mut app, event?, &targets) {
                    input::Outcome::Ignored => {}
                    input::Outcome::Redraw => redraw = true,
                    input::Outcome::Quit => break,
                },
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    });
    // The tty can disappear after poll(), while Terminal::new or draw()
    // queries its size. Only classify terminal I/O failures as a clean hangup.
    match result {
        Err(error)
            if error.downcast_ref::<std::io::Error>().is_some()
                && (stopping.load(Ordering::Relaxed)
                    || input_closed.load(Ordering::Acquire)
                    || terminal::hung_up()?) =>
        {
            Ok(())
        }
        other => other,
    }
}
