use std::{
    io,
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
};
use tdnext_sdk::{
    Client, Handler,
    open_with::{Directory, KEY},
};

pub enum Action {
    List,
    Open(PathBuf, u64),
}
pub enum Reply {
    Handlers(Vec<Handler>),
    OpenFinished(io::Result<()>),
}
pub struct Channel {
    pub requests: SyncSender<Action>,
    pub replies: Receiver<io::Result<Reply>>,
}
impl Channel {
    pub fn connect() -> Option<Self> {
        std::env::var_os("TDNEXT_PLUGIN_SOCKET")?;
        let (requests, input) = mpsc::sync_channel(1);
        let (output, replies) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut client = Client::connect().and_then(|mut client| {
                client.ready()?;
                Ok(client)
            });
            for request in input {
                let reply = match client.as_mut() {
                    Err(error) => Err(io::Error::other(error.to_string())),
                    Ok(client) => match request {
                        Action::List => client.handlers(KEY).map(Reply::Handlers),
                        Action::Open(path, instance) => Ok(Reply::OpenFinished(client.call(
                            KEY,
                            instance,
                            Directory::new(&path),
                        ))),
                    },
                };
                if output.send(reply).is_err() {
                    break;
                }
            }
        });
        Some(Self { requests, replies })
    }
}
