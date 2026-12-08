//! Synchronous client for a session service channel. Drive it on a worker,
//! not a UI thread. `next_message` yields notifications and provider calls.
pub mod open_with;
#[path = "../../patches/services/wire.rs"]
mod wire;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    collections::VecDeque,
    env, io,
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
pub use wire::{Handler, ServiceChange};
pub const SERVICES_CHANGED: Event<ServiceChange> = Event::new(wire::SERVICES_CHANGED_KEY);
use wire::{Frame, Operation};
const WAIT: Duration = Duration::from_secs(6);
type Writer = Arc<Mutex<UnixStream>>;
fn send(writer: &Writer, frame: Frame) -> io::Result<()> {
    let mut socket = writer
        .lock()
        .map_err(|_| io::Error::other("writer stopped"))?;
    let result = wire::write(&mut *socket, &frame);
    if result.is_err() {
        let _ = socket.shutdown(Shutdown::Both);
    }
    result
}
pub struct Registration {
    writer: Writer,
    key: String,
    subscription: bool,
}
impl Drop for Registration {
    fn drop(&mut self) {
        let _ = send(
            &self.writer,
            Frame::Revoke {
                key: self.key.clone(),
                subscription: self.subscription,
            },
        );
    }
}
impl Registration {
    pub fn revoke(self) {
        drop(self);
    }
}
pub enum Message {
    Call { id: u64, key: String, value: Value },
    Event { key: String, value: Value },
}
/// Publish and subscribe using the same constant to bind a key to its payload.
pub struct Event<T> {
    key: &'static str,
    payload: std::marker::PhantomData<fn(T)>,
}
impl<T> Event<T> {
    pub const fn new(key: &'static str) -> Self {
        Self {
            key,
            payload: std::marker::PhantomData,
        }
    }
}
impl<T: DeserializeOwned> Event<T> {
    pub fn decode(&self, message: &Message) -> io::Result<Option<T>> {
        match message {
            Message::Event { key, value } if key == self.key => {
                Ok(Some(serde_json::from_value(value.clone())?))
            }
            _ => Ok(None),
        }
    }
}
pub struct Client {
    reader: UnixStream,
    writer: Writer,
    sequence: u64,
    queued: VecDeque<Message>,
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.reader.shutdown(Shutdown::Both);
    }
}
impl Client {
    pub fn connect() -> io::Result<Self> {
        let socket = env::var_os("TDNEXT_PLUGIN_SOCKET")
            .ok_or_else(|| io::Error::other("no session plugin socket"))?;
        let token = env::var("TDNEXT_PLUGIN_TOKEN").map_err(io::Error::other)?;
        Self::connect_to(Path::new(&socket), token)
    }
    pub fn connect_to(path: &Path, token: String) -> io::Result<Self> {
        let mut reader = UnixStream::connect(path)?;
        reader.set_read_timeout(Some(WAIT))?;
        reader.set_write_timeout(Some(WAIT))?;
        wire::write(
            &mut reader,
            &Frame::Hello {
                token,
                major: wire::MAJOR,
                min_minor: wire::MINOR,
                max_minor: wire::MINOR,
            },
        )?;
        match wire::read(&mut reader)? {
            Frame::Welcome {
                major: wire::MAJOR,
                minor: wire::MINOR,
            } => (),
            Frame::Reject { reason } => return Err(io::Error::other(reason)),
            _ => return Err(io::Error::other("invalid welcome")),
        }
        Ok(Self {
            writer: Arc::new(Mutex::new(reader.try_clone()?)),
            reader,
            sequence: 0,
            queued: VecDeque::new(),
        })
    }
    fn message(frame: Frame) -> io::Result<Message> {
        match frame {
            Frame::Invoke { id, key, value } => Ok(Message::Call { id, key, value }),
            Frame::Event { key, value } => Ok(Message::Event { key, value }),
            _ => Err(io::Error::other("unexpected service frame")),
        }
    }
    fn request(&mut self, operation: Operation) -> io::Result<Value> {
        self.sequence += 1;
        let id = self.sequence;
        send(&self.writer, Frame::Request { id, operation })?;
        let deadline = Instant::now() + WAIT;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "service timed out"))?;
            self.reader.set_read_timeout(Some(remaining))?;
            match wire::read(&mut self.reader).inspect_err(|_| {
                // A partial frame cannot be resumed as the next length prefix.
                let _ = self.reader.shutdown(Shutdown::Both);
            })? {
                Frame::Reply { id: reply, result } if reply == id => {
                    return result.map_err(io::Error::other);
                }
                Frame::Reply { .. } => continue,
                frame if self.queued.len() < 64 => self.queued.push_back(Self::message(frame)?),
                _ => return Err(io::Error::other("plugin inbox full")),
            }
        }
    }
    pub fn provide(&mut self, key: &str, label: &str) -> io::Result<Registration> {
        self.request(Operation::Provide {
            key: key.into(),
            label: label.into(),
        })?;
        Ok(Registration {
            writer: self.writer.clone(),
            key: key.into(),
            subscription: false,
        })
    }
    pub fn subscribe<T: DeserializeOwned>(&mut self, event: &Event<T>) -> io::Result<Registration> {
        let key = event.key;
        self.request(Operation::Subscribe { key: key.into() })?;
        Ok(Registration {
            writer: self.writer.clone(),
            key: key.into(),
            subscription: true,
        })
    }
    pub fn ready(&mut self) -> io::Result<()> {
        self.request(Operation::Ready).map(drop)
    }
    pub fn handlers(&mut self, key: &str) -> io::Result<Vec<Handler>> {
        Ok(serde_json::from_value(
            self.request(Operation::List { key: key.into() })?,
        )?)
    }
    pub fn call<T: Serialize, R: DeserializeOwned>(
        &mut self,
        key: &str,
        instance: u64,
        value: T,
    ) -> io::Result<R> {
        Ok(serde_json::from_value(self.request(Operation::Call {
            key: key.into(),
            instance,
            value: serde_json::to_value(value)?,
        })?)?)
    }
    pub fn emit<T: Serialize>(&self, event: &Event<T>, value: &T) -> io::Result<()> {
        send(
            &self.writer,
            Frame::Emit {
                key: event.key.into(),
                value: serde_json::to_value(value)?,
            },
        )
    }
    pub fn next_message(&mut self) -> io::Result<Message> {
        if let Some(message) = self.queued.pop_front() {
            return Ok(message);
        }
        self.reader.set_read_timeout(None)?;
        Self::message(wire::read(&mut self.reader)?)
    }
    pub fn reply<T: Serialize>(&self, id: u64, result: Result<T, String>) -> io::Result<()> {
        send(
            &self.writer,
            Frame::Reply {
                id,
                result: match result {
                    Ok(v) => Ok(serde_json::to_value(v)?),
                    Err(e) => Err(e),
                },
            },
        )
    }
}
