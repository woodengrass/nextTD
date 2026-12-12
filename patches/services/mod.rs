//! Session-owned service registry. The screen thread never waits on plugin I/O.
mod debug;
mod registry;
mod wire;
use self::{
    registry::{Peer, Permissions, Registry},
    wire::Frame,
};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs, io,
    net::Shutdown,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

#[derive(Deserialize)]
struct Participant {
    id: String,
    launcher: PathBuf,
    companion: Option<Vec<String>>,
    permissions: Permissions,
}
struct Server {
    path: PathBuf,
    participants: Vec<Participant>,
    registry: Mutex<Registry>,
    log: Option<fs::File>,
}
static SERVER: OnceLock<Arc<Server>> = OnceLock::new();
impl Server {
    fn missing<'a>(&self, permissions: &'a Permissions) -> Vec<&'a str> {
        let registry = self.registry.lock().unwrap();
        permissions
            .requires
            .iter()
            .filter(|key| {
                !registry
                    .peers
                    .values()
                    .any(|peer| peer.ready && peer.services.contains_key(*key))
            })
            .map(String::as_str)
            .collect()
    }
    fn credential(&self, command: &mut Command, participant: &Participant) {
        let token = uuid::Uuid::new_v4().to_string();
        self.registry.lock().unwrap().tickets.insert(
            token.clone(),
            (
                self.log.as_ref().map(|_| participant.id.clone()),
                participant.permissions.clone(),
                Instant::now() + Duration::from_secs(30),
            ),
        );
        command
            .env("TDNEXT_PLUGIN_SOCKET", &self.path)
            .env("TDNEXT_PLUGIN_TOKEN", token);
    }
    fn rejected(&self, plugin: Option<&str>, reason: &str) {
        if let Some(log) = &self.log {
            let message = match plugin {
                Some(plugin) => format!("rejected handshake for plugin {plugin:?}: {reason}\n"),
                None => format!("rejected handshake: {reason}\n"),
            };
            debug::write(log, &message);
        }
    }
    fn connect(&self, mut socket: UnixStream) -> io::Result<()> {
        socket.set_read_timeout(Some(Duration::from_secs(2)))?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let Ok(Frame::Hello {
            token,
            major,
            min_minor,
            max_minor,
        }) = wire::read(&mut socket)
        else {
            self.rejected(None, "invalid or missing hello");
            return Err(io::Error::other("expected hello"));
        };
        let permit = self.registry.lock().unwrap().tickets.remove(&token);
        let reason = if major != wire::MAJOR || !(min_minor..=max_minor).contains(&wire::MINOR) {
            Some("unsupported protocol version; server supports 1.0")
        } else if !permit
            .as_ref()
            .is_some_and(|(_, _, expiry)| *expiry > Instant::now())
        {
            Some("invalid or expired credential")
        } else {
            None
        };
        if let Some(reason) = reason {
            self.rejected(
                permit.as_ref().and_then(|(plugin, _, _)| plugin.as_deref()),
                reason,
            );
            return wire::write(
                &mut socket,
                &Frame::Reject {
                    reason: reason.into(),
                },
            );
        }
        let (plugin, permissions, _) = permit.unwrap();
        // A terminal participant can connect before its dependencies have
        // initialized. Only this connection waits, never the PTY launcher.
        let deadline = Instant::now() + Duration::from_secs(4);
        while !permissions.requires.is_empty() {
            let missing = self.missing(&permissions);
            if missing.is_empty() {
                break;
            }
            if Instant::now() >= deadline {
                let reason = format!("required services unavailable: {}", missing.join(", "));
                self.rejected(plugin.as_deref(), &reason);
                return wire::write(&mut socket, &Frame::Reject { reason });
            }
            thread::sleep(Duration::from_millis(50));
        }
        wire::write(
            &mut socket,
            &Frame::Welcome {
                major: wire::MAJOR,
                minor: wire::MINOR,
            },
        )?;
        socket.set_read_timeout(None)?;
        let (out, receiver) = mpsc::sync_channel(16);
        let mut writer = socket.try_clone()?;
        let peer = Peer {
            plugin,
            socket: socket.try_clone()?,
            out,
            permissions,
            ready: false,
            services: Default::default(),
            subscriptions: Default::default(),
        };
        let id = {
            let mut r = self.registry.lock().unwrap();
            let id = r.sequence();
            r.peers.insert(id, peer);
            id
        };
        thread::spawn(move || {
            for frame in receiver {
                if frame.write_to(&mut writer).is_err() {
                    let _ = writer.shutdown(Shutdown::Both);
                    break;
                }
            }
        });
        let mut events = self.log.as_ref().map(|_| String::new());
        while let Ok(frame) = wire::read(&mut socket) {
            let keep_connected = self
                .registry
                .lock()
                .unwrap()
                .dispatch(id, frame, events.as_mut());
            if let (Some(log), Some(events)) = (&self.log, &mut events) {
                debug::write(log, events);
                events.clear();
            }
            if !keep_connected {
                break;
            }
        }
        self.registry
            .lock()
            .unwrap()
            .disconnect(id, events.as_mut());
        if let (Some(log), Some(events)) = (&self.log, events) {
            debug::write(log, &events);
        }
        Ok(())
    }
}

pub fn prepare_pty(command: &mut Command, program: &Path, args: &[String]) {
    command
        .env_remove("TDNEXT_PLUGIN_SOCKET")
        .env_remove("TDNEXT_PLUGIN_TOKEN");
    let Some(server) = SERVER.get() else { return };
    let [run, id] = args else { return };
    if let Some(p) = server
        .participants
        .iter()
        .find(|p| run == "run" && p.id == *id && p.launcher == program && p.companion.is_none())
    {
        server.credential(command, p);
    }
}

pub struct Companions(Option<(mpsc::Sender<()>, thread::JoinHandle<()>)>);

impl Drop for Companions {
    fn drop(&mut self) {
        if let Some((stop, worker)) = self.0.take() {
            drop(stop);
            let _ = worker.join();
        }
    }
}

pub fn start(session: &Path) -> io::Result<Option<Companions>> {
    let Some(config) = std::env::var_os("TDNEXT_SERVICE_CONFIG") else {
        return Ok(None);
    };
    let config = PathBuf::from(config);
    let participants = serde_json::from_slice(&fs::read(&config)?)?;
    let path = config.with_file_name("services.sock");
    let listener = UnixListener::bind(&path)?;
    let log_dir = std::env::var_os("TDNEXT_SERVICE_LOG_DIR").map(PathBuf::from);
    let server = Arc::new(Server {
        path,
        participants,
        registry: Mutex::new(Registry::default()),
        log: log_dir.as_deref().and_then(debug::open_session),
    });
    SERVER
        .set(server.clone())
        .map_err(|_| io::Error::other("duplicate service registry"))?;
    let session = session.file_name().unwrap_or_default().to_owned();
    let s = server.clone();
    let (stop, stopped) = mpsc::channel();
    let worker = thread::spawn(move || {
        let mut waiting: Vec<_> = s
            .participants
            .iter()
            .filter(|p| p.companion.is_some())
            .collect();
        let mut reported = BTreeSet::new();
        let report_after = Instant::now() + Duration::from_secs(4);
        let mut children = Vec::<(Child, Option<debug::Capture>)>::new();
        loop {
            children.retain_mut(|(child, log)| {
                if let Ok(Some(status)) = child.try_wait() {
                    if let Some(log) = log.take() {
                        log.finish(format_args!("Companion exited: {status}"));
                    }
                    false
                } else {
                    true
                }
            });
            let available = {
                let mut r = s.registry.lock().unwrap();
                r.expire();
                if waiting.is_empty() {
                    BTreeSet::new()
                } else {
                    r.peers
                        .values()
                        .filter(|p| p.ready)
                        .flat_map(|p| p.services.keys().cloned())
                        .collect::<BTreeSet<_>>()
                }
            };
            waiting.retain(|p| {
                if !p.permissions.requires.iter().all(|k| available.contains(k)) {
                    if Instant::now() >= report_after && reported.insert(&p.id) {
                        let missing: Vec<_> = p
                            .permissions
                            .requires
                            .iter()
                            .filter(|k| !available.contains(*k))
                            .map(String::as_str)
                            .collect();
                        let missing = missing.join(", ");
                        log::warn!("{} waiting for required services: {missing}", p.id);
                        if let Some(log) = &s.log {
                            debug::write(
                                log,
                                &format!(
                                    "plugin {:?} waiting for required services: {missing}\n",
                                    p.id
                                ),
                            );
                        }
                    }
                    return true;
                }
                let Some((program, args)) =
                    p.companion.as_ref().and_then(|argv| argv.split_first())
                else {
                    return false;
                };
                let mut command = Command::new(program);
                command
                    .args(args)
                    .env("ZELLIJ_SESSION_NAME", &session)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                s.credential(&mut command, p);
                let log = log_dir.as_ref().and_then(|dir| {
                    match debug::Capture::start(dir, &p.id, &mut command) {
                        Ok(log) => Some(log),
                        Err(error) => {
                            log::warn!("Plugin debug logging unavailable for {}: {error}", p.id);
                            if let Some(log) = &s.log {
                                debug::write(
                                    log,
                                    &format!("opening companion log for {}: {error}\n", p.id),
                                );
                            }
                            None
                        }
                    }
                });
                match command.spawn() {
                    Ok(child) => children.push((child, log)),
                    Err(error) => {
                        if let Some(log) = log {
                            log.finish(format_args!("Companion failed to start: {error}"));
                        }
                        log::error!("starting {}: {}", p.id, error);
                    }
                }
                false
            });
            if stopped.recv_timeout(Duration::from_millis(100))
                != Err(mpsc::RecvTimeoutError::Timeout)
            {
                break;
            }
        }
        for (mut child, log) in children {
            let _ = child.kill();
            let status = child.wait();
            if let Some(log) = log {
                match status {
                    Ok(status) => log.finish(format_args!("Companion exited: {status}")),
                    Err(error) => log.finish(format_args!("Waiting for companion: {error}")),
                }
            }
        }
    });
    thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let s = server.clone();
            thread::spawn(move || {
                let _ = s.connect(socket);
            });
        }
    });
    Ok(Some(Companions(Some((stop, worker)))))
}
