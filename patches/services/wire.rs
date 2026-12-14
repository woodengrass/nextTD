use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};

pub const MAJOR: u16 = 1;
pub const SERVICES_CHANGED_KEY: &str = "tdnext.services.changed";
#[derive(Serialize, Deserialize)]
pub struct ServiceChange {}
pub const MINOR: u16 = 0;
const MAX_FRAME: usize = 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Frame {
    Hello {
        token: String,
        major: u16,
        min_minor: u16,
        max_minor: u16,
    },
    Welcome {
        major: u16,
        minor: u16,
    },
    Reject {
        reason: String,
    },
    Request {
        id: u64,
        #[serde(flatten)]
        operation: Operation,
    },
    Reply {
        id: u64,
        result: Result<Value, String>,
    },
    Invoke {
        id: u64,
        key: String,
        value: Value,
    },
    // Publishing and receiving use the same envelope, including at the size limit.
    #[serde(rename = "emit", alias = "event")]
    Event {
        key: String,
        value: Value,
    },
    Revoke {
        key: String,
        subscription: bool,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Operation {
    Provide {
        key: String,
        label: String,
    },
    Subscribe {
        key: String,
    },
    Ready,
    List {
        key: String,
    },
    Call {
        key: String,
        instance: u64,
        value: Value,
    },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handler {
    pub instance: u64,
    pub label: String,
    #[serde(default)]
    pub provider: String,
}

pub fn valid_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= 128 && !label.chars().any(char::is_control)
}

pub struct DeadlineStream<'a>(pub &'a UnixStream, pub Instant);

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_TIMES: std::cell::RefCell<std::collections::VecDeque<Instant>> =
        const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

pub(crate) fn monotonic_now() -> Instant {
    #[cfg(test)]
    if let Some(now) = TEST_TIMES.with(|times| times.borrow_mut().pop_front()) {
        return now;
    }
    Instant::now()
}

impl DeadlineStream<'_> {
    fn remaining(&self) -> io::Result<Option<Duration>> {
        let remaining = self.1.saturating_duration_since(monotonic_now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Some(remaining))
    }

    fn timeout(error: io::Error) -> io::Error {
        if error.kind() == io::ErrorKind::WouldBlock {
            io::ErrorKind::TimedOut.into()
        } else {
            error
        }
    }
}

impl Read for DeadlineStream<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.set_read_timeout(self.remaining()?)?;
        self.0.read(buffer).map_err(Self::timeout)
    }
}

impl Write for DeadlineStream<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0.set_write_timeout(self.remaining()?)?;
        self.0.write(buffer).map_err(Self::timeout)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub fn read<T: DeserializeOwned>(input: &mut impl Read) -> io::Result<T> {
    let mut prefix = [0; 4];
    input.read_exact(&mut prefix)?;
    let size = u32::from_be_bytes(prefix) as usize;
    if size > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame exceeds 1 MiB",
        ));
    }
    let mut bytes = vec![0; size];
    input.read_exact(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}
pub fn write(output: &mut impl Write, frame: &Frame) -> io::Result<()> {
    EncodedFrame::new(frame)?.write_to(output)
}

pub struct EncodedFrame(Vec<u8>);

impl EncodedFrame {
    pub fn new(frame: &Frame) -> io::Result<Self> {
        let bytes = serde_json::to_vec(frame)?;
        if bytes.len() > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frame exceeds 1 MiB",
            ));
        }
        Ok(Self(bytes))
    }

    pub fn write_to(&self, output: &mut impl Write) -> io::Result<()> {
        output.write_all(&(self.0.len() as u32).to_be_bytes())?;
        output.write_all(&self.0)
    }
}
