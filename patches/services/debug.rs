use std::{
    fmt,
    fs::{File, OpenOptions},
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

pub fn open(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create_new(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

pub fn record(file: Option<&File>, message: fmt::Arguments<'_>) {
    if let Some(mut file) = file {
        let _ = writeln!(file, "{message}");
    }
}
