use std::{
    io,
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
};
use tdnext_sdk::{
    Client, Handler,
    open_with::{Action as Kind, Request},
};

pub enum Action {
    List(bool),
    Open(PathBuf, Choice, Option<String>),
}
#[derive(Clone, PartialEq, Eq)]
pub struct Choice {
    pub kind: Kind,
    pub handler: Handler,
}
pub enum Reply {
    Handlers(bool, io::Result<Vec<Choice>>),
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
                        Action::List(directory) => {
                            let kinds: &[Kind] = if directory {
                                &[Kind::Directory]
                            } else {
                                &[Kind::Explain, Kind::Edit]
                            };
                            let handlers =
                                kinds.iter().try_fold(Vec::new(), |mut choices, &kind| {
                                    choices.extend(
                                        client
                                            .handlers(kind.key())?
                                            .into_iter()
                                            .map(|handler| Choice { kind, handler }),
                                    );
                                    Ok(choices)
                                });
                            Ok(Reply::Handlers(directory, handlers))
                        }
                        Action::Open(path, choice, instruction) => {
                            let mut request = Request::new(&path);
                            request.instruction = instruction;
                            Ok(Reply::OpenFinished(client.call(
                                choice.kind.key(),
                                choice.handler.instance,
                                request,
                            )))
                        }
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
