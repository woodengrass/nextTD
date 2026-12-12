//! Session-owned service registry. The screen thread never waits on plugin I/O.
mod debug;
mod registry;
mod wire;
use self::{
    registry::{Delivery, Peer, Permissions, Registry, Ticket},
    wire::{DeadlineStream, Frame},
};
use crossbeam::channel::{bounded, select_biased};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs, io,
    net::Shutdown,
    os::unix::{
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Mutex, OnceLock,
    },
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

const HANDSHAKE_LIMIT: usize = 16;
const HELLO_TIMEOUT: Duration = Duration::from_secs(2);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(6);

struct HandshakeSlot(Arc<AtomicUsize>);

impl Drop for HandshakeSlot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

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
            Ticket {
                provider: participant.id.clone(),
                permissions: participant.permissions.clone(),
                expiry: Instant::now() + Duration::from_secs(30),
            },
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
    fn connect(
        &self,
        mut socket: UnixStream,
        accepted: Instant,
        slot: HandshakeSlot,
    ) -> io::Result<()> {
        let mut handshake = DeadlineStream(&socket, accepted + HELLO_TIMEOUT);
        let Ok(Frame::Hello {
            token,
            major,
            min_minor,
            max_minor,
        }) = wire::read(&mut handshake)
        else {
            self.rejected(None, "invalid or missing hello");
            return Err(io::Error::other("expected hello"));
        };
        handshake.1 = accepted + HANDSHAKE_TIMEOUT;
        let permit = self.registry.lock().unwrap().tickets.remove(&token);
        let reason = if major != wire::MAJOR || !(min_minor..=max_minor).contains(&wire::MINOR) {
            Some("unsupported protocol version; server supports 1.0")
        } else if !permit
            .as_ref()
            .is_some_and(|ticket| ticket.expiry > Instant::now())
        {
            Some("invalid or expired credential")
        } else {
            None
        };
        if let Some(reason) = reason {
            self.rejected(
                permit.as_ref().map(|ticket| ticket.provider.as_str()),
                reason,
            );
            return wire::write(
                &mut handshake,
                &Frame::Reject {
                    reason: reason.into(),
                },
            );
        }
        let Ticket {
            provider,
            permissions,
            ..
        } = permit.unwrap();
        // A terminal participant can connect before its dependencies have
        // initialized. Only this connection waits, never the PTY launcher.
        // Leave time to send a rejection within the overall handshake deadline.
        let deadline =
            (Instant::now() + Duration::from_secs(4)).min(handshake.1 - Duration::from_millis(100));
        while !permissions.requires.is_empty() {
            let missing = self.missing(&permissions);
            if missing.is_empty() {
                break;
            }
            if Instant::now() >= deadline {
                let reason = format!("required services unavailable: {}", missing.join(", "));
                self.rejected(Some(&provider), &reason);
                return wire::write(&mut handshake, &Frame::Reject { reason });
            }
            thread::sleep(
                Duration::from_millis(50).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
        wire::write(
            &mut handshake,
            &Frame::Welcome {
                major: wire::MAJOR,
                minor: wire::MINOR,
            },
        )?;
        socket.set_read_timeout(None)?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let (out, receiver) = bounded::<Delivery>(16);
        // Changes are coalesced invalidations. They never consume reply slots.
        let (changed, changes) = bounded(1);
        let mut writer = socket.try_clone()?;
        let peer = Peer {
            provider,
            socket: socket.try_clone()?,
            out,
            changed,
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
        drop(slot);
        thread::spawn(move || loop {
            let result = select_biased! {
                recv(receiver) -> delivery => match delivery {
                    Ok(delivery) => delivery.write_to(&mut writer),
                    Err(_) => break,
                },
                recv(changes) -> change => match change {
                    Ok(()) => wire::write(&mut writer, &Frame::Event {
                        key: wire::SERVICES_CHANGED_KEY.into(),
                        value: serde_json::json!(wire::ServiceChange {}),
                    }),
                    Err(_) => break,
                },
            };
            if result.is_err() {
                let _ = writer.shutdown(Shutdown::Both);
                break;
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

fn companion_exited(child: &Child) -> bool {
    unsafe {
        let mut status = std::mem::zeroed::<libc::siginfo_t>();
        libc::waitid(
            libc::P_PID,
            child.id() as libc::id_t,
            &mut status,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        ) == 0
            && status.si_pid() != 0
    }
}

fn stop_companion(child: &mut Child, log: Option<debug::Capture>) {
    // Kill the group before reaping its leader so its ID cannot be recycled.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
    let status = child.wait();
    if let Some(log) = log {
        match status {
            Ok(status) => log.finish(format_args!("Companion exited: {status}")),
            Err(error) => log.finish(format_args!("Waiting for companion: {error}")),
        }
    }
}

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
                if companion_exited(child) {
                    stop_companion(child, log.take());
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
                    .process_group(0)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                unsafe {
                    command.pre_exec(|| {
                        // Keep Rust's exec-error pipe usable until exec itself.
                        close_fds::set_fds_cloexec(3, &[]);
                        Ok(())
                    });
                }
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
            stop_companion(&mut child, log);
        }
    });
    thread::spawn(move || {
        let pending = Arc::new(AtomicUsize::new(0));
        for socket in listener.incoming().flatten() {
            let accepted = Instant::now();
            if pending
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
                    (count < HANDSHAKE_LIMIT).then_some(count + 1)
                })
                .is_err()
            {
                continue;
            }
            let slot = HandshakeSlot(pending.clone());
            let s = server.clone();
            thread::spawn(move || {
                let _ = s.connect(socket, accepted, slot);
            });
        }
    });
    Ok(Some(Companions(Some((stop, worker)))))
}
