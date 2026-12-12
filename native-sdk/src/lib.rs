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
use wire::{DeadlineStream, Frame, Operation};
const WAIT: Duration = Duration::from_secs(6);
type Writer = Arc<Mutex<UnixStream>>;
fn send(writer: &Writer, frame: Frame) -> io::Result<()> {
    let frame = wire::EncodedFrame::new(&frame)?;
    let mut socket = writer
        .lock()
        .map_err(|_| io::Error::other("writer stopped"))?;
    let result = frame.write_to(&mut *socket);
    if result.is_err() {
        let _ = socket.shutdown(Shutdown::Both);
    }
    result
}
#[must_use = "dropping the registration revokes it"]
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
    reader: Option<UnixStream>,
    writer: Writer,
    sequence: u64,
    queued: VecDeque<Message>,
}
impl Drop for Client {
    fn drop(&mut self) {
        self.close();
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
        let reader = UnixStream::connect(path)?;
        let mut handshake = DeadlineStream(&reader, Instant::now() + WAIT);
        wire::write(
            &mut handshake,
            &Frame::Hello {
                token,
                major: wire::MAJOR,
                min_minor: wire::MINOR,
                max_minor: wire::MINOR,
            },
        )?;
        match wire::read(&mut handshake)? {
            Frame::Welcome {
                major: wire::MAJOR,
                minor: wire::MINOR,
            } => (),
            Frame::Reject { reason } => return Err(io::Error::other(reason)),
            _ => return Err(io::Error::other("invalid welcome")),
        }
        reader.set_write_timeout(Some(WAIT))?;
        Ok(Self {
            writer: Arc::new(Mutex::new(reader.try_clone()?)),
            reader: Some(reader),
            sequence: 0,
            queued: VecDeque::new(),
        })
    }
    fn close(&mut self) {
        if let Some(reader) = self.reader.take() {
            let _ = reader.shutdown(Shutdown::Both);
        }
        self.queued.clear();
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
        self.receive_reply(id)
            .inspect_err(|_| {
                // Without the reply, the server may have applied a request
                // whose registration the client will never own.
                self.close();
            })?
            .map_err(io::Error::other)
    }
    fn receive_reply(&mut self, id: u64) -> io::Result<Result<Value, String>> {
        let reader = self.reader.as_ref().ok_or(io::ErrorKind::NotConnected)?;
        let mut stream = DeadlineStream(reader, Instant::now() + WAIT);
        loop {
            match wire::read(&mut stream)? {
                Frame::Reply { id: reply, result } if reply == id => {
                    return Ok(result);
                }
                Frame::Reply { .. } => continue,
                Frame::Event { ref key, .. }
                    if key == wire::SERVICES_CHANGED_KEY
                        && self.queued.iter().any(|message| {
                            matches!(message, Message::Event { key, .. } if key == wire::SERVICES_CHANGED_KEY)
                        }) => continue,
                frame if self.queued.len() < 64 => self.queued.push_back(Self::message(frame)?),
                _ => return Err(io::Error::other("plugin inbox full")),
            }
        }
    }
    pub fn provide(&mut self, key: &str, label: &str) -> io::Result<Registration> {
        if !wire::valid_label(label) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid label"));
        }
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
            Frame::Event {
                key: event.key.into(),
                value: serde_json::to_value(value)?,
            },
        )
    }
    pub fn next_message(&mut self) -> io::Result<Message> {
        if let Some(message) = self.queued.pop_front() {
            return Ok(message);
        }
        let reader = self.reader.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        reader.set_read_timeout(None)?;
        Self::message(wire::read(reader)?)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        thread,
    };

    #[test]
    fn ready_deadline_covers_both_parts_of_a_reply_frame() {
        let (reader, mut server) = UnixStream::pair().unwrap();
        let mut client = Client {
            writer: Arc::new(Mutex::new(reader.try_clone().unwrap())),
            reader: Some(reader),
            sequence: 0,
            queued: VecDeque::new(),
        };
        let host = thread::spawn(move || {
            let Frame::Request {
                id,
                operation: Operation::Ready,
            } = wire::read(&mut server).unwrap()
            else {
                panic!("expected ready");
            };
            let mut reply = Vec::new();
            wire::write(
                &mut reply,
                &Frame::Reply {
                    id,
                    result: Ok(Value::Null),
                },
            )
            .unwrap();
            thread::sleep(Duration::from_millis(3_600));
            server.write_all(&reply[..4]).unwrap();
            thread::sleep(Duration::from_millis(3_600));
            let _ = server.write_all(&reply[4..]);
        });
        let start = Instant::now();
        let result = client.ready();
        let elapsed = start.elapsed();
        host.join().unwrap();
        assert!(
            matches!(result, Err(ref err) if err.kind() == io::ErrorKind::TimedOut),
            "ready returned {result:?} after {elapsed:?}"
        );
        assert!(
            elapsed < WAIT + Duration::from_secs(1),
            "ready timed out after {elapsed:?}"
        );
    }

    #[test]
    fn provide_rejects_invalid_labels_before_writing_and_closes_on_inbox_overflow() {
        let (reader, mut server) = UnixStream::pair().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut client = Client {
            writer: Arc::new(Mutex::new(reader.try_clone().unwrap())),
            reader: Some(reader),
            sequence: 0,
            queued: VecDeque::new(),
        };
        let host = thread::spawn(move || {
            let Frame::Request {
                id,
                operation: Operation::Provide { label, .. },
            } = wire::read(&mut server).unwrap()
            else {
                panic!("expected a registration request");
            };
            assert_eq!(label, "Example");
            for _ in 0..65 {
                wire::write(
                    &mut server,
                    &Frame::Event {
                        key: "other.event".into(),
                        value: Value::Null,
                    },
                )
                .unwrap();
            }
            // The host has already processed Provide and must see a disconnect
            // to remove the registration that the client cannot own.
            let _ = wire::write(
                &mut server,
                &Frame::Reply {
                    id,
                    result: Ok(Value::Null),
                },
            );
            server.read(&mut [0])
        });
        let overlong = "é".repeat(65);
        for label in ["", "contains\tcontrol", &overlong] {
            let Err(error) = client.provide("example.service", label) else {
                panic!("invalid label was registered");
            };
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            assert_eq!(error.to_string(), "invalid label");
        }
        let Err(error) = client.provide("example.service", "Example") else {
            panic!("overflowing the inbox should fail provide");
        };
        assert_eq!(error.to_string(), "plugin inbox full");
        assert!(
            matches!(host.join().unwrap(), Ok(0)),
            "provide failed with plugin inbox full but left the connection open"
        );
        let Err(error) = client.next_message() else {
            panic!("a failed connection cannot deliver any more messages");
        };
        assert_eq!(error.kind(), io::ErrorKind::NotConnected);
    }
}
