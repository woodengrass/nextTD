//! File and directory actions. Path bytes round-trip Unix names without loss.
use serde::{Deserialize, Serialize};
use std::{ffi::OsStr, io, os::unix::ffi::OsStrExt, path::Path};

use crate::{Client, Message};

pub const KEY: &str = "tdnext.open-with.v1";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Directory,
    Explain,
    Edit,
}
impl Action {
    pub fn key(self) -> &'static str {
        match self {
            Self::Directory => KEY,
            Self::Explain => "tdnext.explain-file.v1",
            Self::Edit => "tdnext.edit-file.v1",
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Request {
    path: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instruction: Option<String>,
}
impl Request {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.as_os_str().as_bytes().to_vec(),
            instruction: None,
        }
    }
    pub fn path(&self) -> &Path {
        Path::new(OsStr::from_bytes(&self.path))
    }
}
pub type Directory = Request;

pub fn serve(label: &str, open: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    serve_actions(&[(Action::Directory, label)], |_, request| {
        open(request.path())
    })
}

/// Register each supported action with its user-facing menu label on one connection.
pub fn serve_actions(
    actions: &[(Action, &str)],
    open: impl Fn(Action, Request) -> io::Result<()>,
) -> io::Result<()> {
    let mut client = Client::connect()?;
    let _registrations = actions
        .iter()
        .map(|(action, label)| client.provide(action.key(), label))
        .collect::<io::Result<Vec<_>>>()?;
    client.ready()?;
    loop {
        if let Message::Call { id, key, value } = client.next_message()? {
            let result = actions
                .iter()
                .find(|(action, _)| action.key() == key)
                .ok_or_else(|| io::Error::other("unknown service"))
                .and_then(|(action, _)| open(*action, serde_json::from_value(value)?));
            client.reply(id, result.map_err(|e| e.to_string()))?;
        }
    }
}

/// Launch a floating pane directly with the given working directory and argv.
pub fn new_pane(directory: &Path, executable: &Path, args: &[&str]) -> io::Result<()> {
    let core =
        std::env::var_os("TDNEXT_ZELLIJ").ok_or_else(|| io::Error::other("no desktop core"))?;
    let output = std::process::Command::new(core)
        .args([
            "action",
            "new-pane",
            "--floating",
            "--close-on-exit",
            "--cwd",
        ])
        .arg(directory)
        .arg("--")
        .arg(executable)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(())
}
