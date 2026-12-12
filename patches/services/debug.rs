use std::{
    fmt,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::OwnedFd,
        unix::{fs::OpenOptionsExt, net::UnixStream},
    },
    path::Path,
    process::Command,
    thread::{self, JoinHandle},
};

pub fn open_session(dir: &Path) -> Option<File> {
    let path = dir.join("services.log");
    match OpenOptions::new().append(true).open(&path) {
        Ok(file) => Some(file),
        Err(error) => {
            log::warn!(
                "Plugin debug logging unavailable at {}: {error}",
                path.display()
            );
            None
        }
    }
}

pub fn write(mut file: &File, message: &str) {
    if message.is_empty() {
        return;
    }
    if let Err(error) = file.write_all(message.as_bytes()) {
        log::warn!("Writing plugin debug log: {error}");
    }
}

pub struct Capture {
    output: UnixStream,
    worker: JoinHandle<File>,
}

impl Capture {
    pub fn start(dir: &Path, plugin: &str, command: &mut Command) -> io::Result<Self> {
        let (mut input, output) = UnixStream::pair()?;
        let stdout = OwnedFd::from(output.try_clone()?);
        let stderr = OwnedFd::from(output.try_clone()?);
        let mut file = OpenOptions::new()
            .create_new(true)
            .append(true)
            .mode(0o600)
            .open(dir.join(format!("plugin-{plugin}.log")))?;
        let worker = thread::Builder::new().spawn(move || {
            // Reserve space for the truncation notice and exit status.
            const OUTPUT_LIMIT: u64 = 4 * 1024 * 1024 - 256;
            if let Err(error) =
                io::copy(&mut Read::by_ref(&mut input).take(OUTPUT_LIMIT), &mut file)
            {
                log::warn!("Capturing companion output: {error}");
            }
            // Keep consuming output so a full log does not stall the companion.
            if let Ok(1) = io::copy(&mut Read::by_ref(&mut input).take(1), &mut io::sink()) {
                write(&file, "\nCompanion output truncated\n");
                let _ = io::copy(&mut input, &mut io::sink());
            }
            file
        })?;
        command.stdout(stdout).stderr(stderr);
        Ok(Self { output, worker })
    }

    pub fn finish(self, message: fmt::Arguments<'_>) {
        // The child has exited. Drain the bytes already sent even if a
        // descendant still holds an inherited output descriptor.
        let _ = self.output.shutdown(Shutdown::Write);
        if let Ok(file) = self.worker.join() {
            write(&file, &format!("\n{message}\n"));
        }
    }
}
