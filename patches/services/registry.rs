use super::wire::{EncodedFrame, Frame, Handler, Operation, SERVICES_CHANGED_KEY};
use crossbeam::channel::Sender;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    io,
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Permissions {
    pub provides: Vec<String>,
    pub requires: Vec<String>,
    pub optional: Vec<String>,
    pub publishes: Vec<String>,
    pub subscribes: Vec<String>,
}

pub struct Peer {
    pub plugin: Option<String>,
    pub socket: UnixStream,
    pub out: Sender<Delivery>,
    pub changed: Sender<()>,
    pub permissions: Permissions,
    pub ready: bool,
    pub services: BTreeMap<String, String>,
    pub subscriptions: BTreeSet<String>,
}
impl Peer {
    fn send(&self, delivery: Delivery) {
        if self.out.try_send(delivery).is_err() {
            let _ = self.socket.shutdown(Shutdown::Both);
        }
    }
}

pub enum Delivery {
    Frame(Arc<EncodedFrame>),
    Replies(Vec<EncodedFrame>),
}

impl Delivery {
    pub fn write_to(self, writer: &mut UnixStream) -> io::Result<()> {
        match self {
            Self::Frame(frame) => frame.write_to(writer),
            Self::Replies(replies) => {
                for reply in replies {
                    reply.write_to(writer)?;
                }
                Ok(())
            }
        }
    }
}

struct Pending {
    caller: u64,
    request: u64,
    provider: u64,
    key: String,
    deadline: Instant,
}
#[derive(Default)]
pub struct Registry {
    next: u64,
    pub peers: BTreeMap<u64, Peer>,
    calls: BTreeMap<u64, Pending>,
    pub tickets: BTreeMap<String, (Option<String>, Permissions, Instant)>,
}

fn record_service(
    log: Option<&mut String>,
    action: &str,
    plugin: Option<&str>,
    key: &str,
    label: &str,
) {
    if let (Some(log), Some(plugin)) = (log, plugin) {
        let _ = writeln!(
            log,
            "{action} plugin {plugin:?} service {key:?} label {label:?}"
        );
    }
}

impl Registry {
    fn emit(&self, key: &str, value: Value) -> io::Result<()> {
        let encoded = Arc::new(EncodedFrame::new(&Frame::Event {
            key: key.into(),
            value,
        })?);
        for peer in self
            .peers
            .values()
            .filter(|peer| peer.ready && peer.subscriptions.contains(key))
        {
            peer.send(Delivery::Frame(encoded.clone()));
        }
        Ok(())
    }
    fn changed(&self) {
        for peer in self
            .peers
            .values()
            .filter(|peer| peer.ready && peer.subscriptions.contains(SERVICES_CHANGED_KEY))
        {
            let _ = peer.changed.try_send(());
        }
    }
    pub fn sequence(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
    fn answer(&self, caller: u64, id: u64, result: Result<Value, String>) {
        if let Some(peer) = self.peers.get(&caller) {
            let frame = EncodedFrame::new(&Frame::Reply { id, result }).unwrap_or_else(|_| {
                EncodedFrame::new(&Frame::Reply {
                    id,
                    result: Err("frame_too_large".into()),
                })
                .expect("small error reply fits in a frame")
            });
            peer.send(Delivery::Frame(Arc::new(frame)));
        }
    }
    fn cancel(&mut self, reason: &str, condition: impl Fn(&Pending) -> bool) {
        let ids: Vec<_> = self
            .calls
            .iter()
            .filter(|(_, call)| condition(call))
            .map(|(id, _)| *id)
            .collect();
        let mut replies = BTreeMap::<_, Vec<_>>::new();
        for id in ids {
            let call = self.calls.remove(&id).unwrap();
            if self.peers.contains_key(&call.caller) {
                let reply = EncodedFrame::new(&Frame::Reply {
                    id: call.request,
                    result: Err(reason.into()),
                })
                .expect("small error reply fits in a frame");
                replies.entry(call.caller).or_default().push(reply);
            }
        }
        for (caller, replies) in replies {
            self.peers[&caller].send(Delivery::Replies(replies));
        }
    }
    pub fn disconnect(&mut self, id: u64, mut log: Option<&mut String>) {
        let peer = self.peers.remove(&id);
        self.calls.retain(|_, call| call.caller != id);
        self.cancel("provider_gone", |call| call.provider == id);
        if let Some(peer) = peer {
            let changed = peer.ready && !peer.services.is_empty();
            for (key, label) in peer.services {
                record_service(
                    log.as_deref_mut(),
                    "revoked",
                    peer.plugin.as_deref(),
                    &key,
                    &label,
                );
            }
            if changed {
                self.changed();
            }
        }
    }
    pub fn expire(&mut self) {
        let now = Instant::now();
        self.tickets.retain(|_, (_, _, expiry)| *expiry > now);
        self.cancel("timeout", |call| call.deadline <= now);
    }
    fn request(
        &mut self,
        caller: u64,
        id: u64,
        op: Operation,
        log: Option<&mut String>,
    ) -> Result<Option<Value>, String> {
        let peer = self.peers.get_mut(&caller).ok_or("disconnected")?;
        match op {
            Operation::Provide { key, label } if peer.permissions.provides.contains(&key) => {
                if label.is_empty() || label.len() > 128 || label.chars().any(char::is_control) {
                    return Err("invalid label".into());
                }
                if peer.services.contains_key(&key) {
                    return Err("already registered".into());
                }
                record_service(log, "registered", peer.plugin.as_deref(), &key, &label);
                peer.services.insert(key, label);
                if peer.ready {
                    self.changed();
                }
            }
            Operation::Subscribe { key } if peer.permissions.subscribes.contains(&key) => {
                if !peer.subscriptions.insert(key) {
                    return Err("already subscribed".into());
                }
            }
            Operation::Ready => {
                if !peer.ready {
                    peer.ready = true;
                    if !peer.services.is_empty() {
                        self.changed();
                    }
                }
            }
            Operation::List { key }
                if peer.permissions.optional.contains(&key)
                    || peer.permissions.requires.contains(&key) =>
            {
                let handlers: Vec<_> = self
                    .peers
                    .iter()
                    .filter(|(_, p)| p.ready)
                    .filter_map(|(&instance, p)| {
                        Some(Handler {
                            instance,
                            label: p.services.get(&key)?.clone(),
                        })
                    })
                    .collect();
                return Ok(Some(serde_json::json!(handlers)));
            }
            Operation::Call {
                key,
                instance,
                value,
            } if peer.permissions.optional.contains(&key)
                || peer.permissions.requires.contains(&key) =>
            {
                if caller == instance {
                    return Err("self_call".into());
                }
                if self.calls.len() >= 128 {
                    return Err("busy".into());
                }
                let route = self.sequence();
                let provider = self
                    .peers
                    .get(&instance)
                    .filter(|p| p.ready && p.services.contains_key(&key))
                    .ok_or("provider_gone")?;
                let invoke = EncodedFrame::new(&Frame::Invoke {
                    id: route,
                    key: key.clone(),
                    value,
                })
                .map_err(|_| "frame_too_large")?;
                provider.send(Delivery::Frame(Arc::new(invoke)));
                self.calls.insert(
                    route,
                    Pending {
                        caller,
                        request: id,
                        provider: instance,
                        key,
                        deadline: Instant::now() + Duration::from_secs(4),
                    },
                );
                return Ok(None);
            }
            _ => return Err("undeclared capability".into()),
        }
        Ok(Some(Value::Null))
    }
    pub fn dispatch(&mut self, who: u64, frame: Frame, log: Option<&mut String>) -> bool {
        match frame {
            Frame::Request { id, operation } => match self.request(who, id, operation, log) {
                Ok(Some(value)) => self.answer(who, id, Ok(value)),
                Err(error) => self.answer(who, id, Err(error)),
                Ok(None) => (),
            },
            Frame::Reply { id, result } => {
                if self.calls.get(&id).is_some_and(|p| p.provider == who) {
                    let p = self.calls.remove(&id).unwrap();
                    self.answer(p.caller, p.request, result);
                }
            }
            Frame::Event { key, value } => {
                if key == SERVICES_CHANGED_KEY
                    || !self.peers[&who].permissions.publishes.contains(&key)
                {
                    return false;
                }
                return self.emit(&key, value).is_ok();
            }
            Frame::Revoke { key, subscription } => {
                let p = self.peers.get_mut(&who).unwrap();
                if subscription {
                    p.subscriptions.remove(&key);
                } else {
                    let removed = p.services.remove(&key);
                    if let Some(label) = &removed {
                        record_service(log, "revoked", p.plugin.as_deref(), &key, label);
                    }
                    let changed = p.ready && removed.is_some();
                    self.cancel("provider_gone", |p| p.provider == who && p.key == key);
                    if changed {
                        self.changed();
                    }
                }
            }
            _ => return false,
        }
        true
    }
}
