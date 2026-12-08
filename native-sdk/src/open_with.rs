//! Directory handlers return `()` once the requested action has started.
//! Unix path bytes preserve names that cannot be represented as UTF-8.
use serde::{Deserialize, Serialize};
use std::{ffi::OsStr, io, os::unix::ffi::OsStrExt, path::Path};

use crate::{Client, Message};

pub const KEY: &str = "tdnext.open-with.v1";

#[derive(Serialize, Deserialize)]
pub struct Directory {
    path: Vec<u8>,
}
impl Directory {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.as_os_str().as_bytes().to_vec(),
        }
    }
    pub fn path(&self) -> &Path {
        Path::new(OsStr::from_bytes(&self.path))
    }
}

pub fn serve(label: &str, open: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    let mut client = Client::connect()?;
    let _registration = client.provide(KEY, label)?;
    client.ready()?;
    loop {
        if let Message::Call { id, key, value } = client.next_message()? {
            let result = if key == KEY {
                serde_json::from_value::<Directory>(value)
                    .map_err(io::Error::from)
                    .and_then(|dir| open(dir.path()))
            } else {
                Err(io::Error::other("unknown service"))
            };
            client.reply(id, result.map_err(|e| e.to_string()))?;
        }
    }
}
