use super::wire::{Frame, Handler, Operation};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    net::Shutdown,
    os::unix::net::UnixStream,
    sync::mpsc::SyncSender,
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
    pub socket: UnixStream,
    pub out: SyncSender<Frame>,
    pub permissions: Permissions,
    pub ready: bool,
    pub services: BTreeMap<String, String>,
    pub subscriptions: BTreeSet<String>,
}
impl Peer {
    fn send(&self, frame: Frame) {
        if self.out.try_send(frame).is_err() {
            let _ = self.socket.shutdown(Shutdown::Both);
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
    pub tickets: BTreeMap<String, (Permissions, Instant)>,
}
impl Registry {
    pub fn sequence(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
    fn answer(&self, caller: u64, id: u64, result: Result<Value, String>) {
        if let Some(peer) = self.peers.get(&caller) {
            peer.send(Frame::Reply { id, result })
        }
    }
    fn cancel(&mut self, reason: &str, condition: impl Fn(&Pending) -> bool) {
        let ids: Vec<_> = self
            .calls
            .iter()
            .filter(|(_, call)| condition(call))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(call) = self.calls.remove(&id) {
                self.answer(call.caller, call.request, Err(reason.into()));
            }
        }
    }
    pub fn disconnect(&mut self, id: u64) {
        self.peers.remove(&id);
        self.calls.retain(|_, call| call.caller != id);
        self.cancel("provider_gone", |call| call.provider == id);
    }
    pub fn expire(&mut self) {
        let now = Instant::now();
        self.tickets.retain(|_, (_, expiry)| *expiry > now);
        self.cancel("timeout", |call| call.deadline <= now);
    }
    fn request(&mut self, caller: u64, id: u64, op: Operation) -> Result<Option<Value>, String> {
        let peer = self.peers.get_mut(&caller).ok_or("disconnected")?;
        match op {
            Operation::Provide { key, label } if peer.permissions.provides.contains(&key) => {
                if label.is_empty() || label.len() > 128 || label.chars().any(char::is_control) {
                    return Err("invalid label".into());
                }
                if peer.services.contains_key(&key) {
                    return Err("already registered".into());
                }
                peer.services.insert(key, label);
            }
            Operation::Subscribe { key } if peer.permissions.subscribes.contains(&key) => {
                if !peer.subscriptions.insert(key) {
                    return Err("already subscribed".into());
                }
            }
            Operation::Ready => peer.ready = true,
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
                if self.calls.len() >= 128 {
                    return Err("busy".into());
                }
                let route = self.sequence();
                let provider = self
                    .peers
                    .get(&instance)
                    .filter(|p| p.ready && p.services.contains_key(&key))
                    .ok_or("provider_gone")?;
                provider.send(Frame::Invoke {
                    id: route,
                    key: key.clone(),
                    value,
                });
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
    pub fn dispatch(&mut self, who: u64, frame: Frame) -> bool {
        match frame {
            Frame::Request { id, operation } => match self.request(who, id, operation) {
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
            Frame::Emit { key, value } => {
                if !self.peers[&who].permissions.publishes.contains(&key) {
                    return false;
                }
                for p in self
                    .peers
                    .values()
                    .filter(|p| p.ready && p.subscriptions.contains(&key))
                {
                    p.send(Frame::Event {
                        key: key.clone(),
                        value: value.clone(),
                    });
                }
            }
            Frame::Revoke { key, subscription } => {
                let p = self.peers.get_mut(&who).unwrap();
                if subscription {
                    p.subscriptions.remove(&key);
                } else {
                    p.services.remove(&key);
                    self.cancel("provider_gone", |p| p.provider == who && p.key == key);
                }
            }
            _ => return false,
        }
        true
    }
}
