//! The daemon (AGL-076): it holds the runs of the sessions its clients
//! open and serves them on its one socket (D7), in the protocol of
//! `agentlibre-proto` (D2, D8). A run's question goes to the client that
//! opened it when that client has a human, and is refused otherwise (D11);
//! a second `open` of a running session attaches to its run (D12); an
//! engine a run launched is stopped when no run uses it any more (D16).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, BufReader};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use agentlibre_proto::{self as proto, Ask, Lines, Read, Reply, Request};

use agentlibre_core::backend::llama::Llama;
use agentlibre_core::backend::strata::Strata;
use agentlibre_core::backend::{Backend, Message as ChatMessage, Prompt};
use agentlibre_common::reasoning::ReasoningLevel;
use agentlibre_core::engine::{Consent, Engine, Others, rebind_url, remove_record, systemctl, unit_active, unit_main_pid, unit_name};
use agentlibre_forge::forge;
use agentlibre_core::function::Function;
use agentlibre_core::grammar::{Expr, Grammar};
use agentlibre_common::i18n::{Lang, m};
use agentlibre_forge::memory::MemoryAction;
use agentlibre_common::paths::Paths;
use agentlibre_core::phase::Observer;
use agentlibre_core::plane::{self, Command, Inbox, Run, Sent, wire};
use agentlibre_core::session::Session;
use agentlibre_common::settings::{ContinueOn, ServerKind, Settings, UserFile};
use agentlibre_core::stop::Stop;
use agentlibre_common::tr;
use agentlibre_core::whisper::{Draft, Voice};

pub use error::Error;
use servers::{Clock, SWEEP_POLL};


mod clients;
mod error;
mod evict;
mod flow;
mod look;
mod servers;
mod session;

/// The daemon's socket of `runtime`, agentLIBRE's runtime directory (D7):
/// the clients' crate names it, so client and server name the same file
/// (AGL-121, D29).
pub fn socket_path(runtime: &Path) -> PathBuf {
    agentlibre_client::socket_path(runtime)
}

/// Serves the planes on the socket until the process ends.
pub fn serve(paths: Paths) -> Result<(), Error> {
    let runtime = paths.runtime.clone().ok_or(Error::NoRuntime)?;
    let listener = bind(&runtime)?;
    // The daemon's ear for the wakes its flows wait on (D18, D20).
    let (needs, inbox) = mpsc::channel();
    let daemon = Arc::new(Daemon {
        needs,
        paths,
        state: Mutex::new(State::default()),
        loading: Mutex::new(HashSet::new()),
        loaded: Condvar::new(),
        flow_gate: flow::Gate::default(),
    });
    thread::spawn({
        let daemon = Arc::clone(&daemon);
        move || daemon.flow_turns(inbox)
    });
    // The idle clock of D2: a server no turn rewinds is stopped once its
    // `idle_stop` passes, so a loaded model does not sit on the GPU while
    // nobody talks; the next turn asks for a server again as on a cold start.
    thread::spawn({
        let daemon = Arc::clone(&daemon);
        move || loop {
            thread::sleep(SWEEP_POLL);
            daemon.sweep();
            daemon.unload();
            daemon.auto_continue();
        }
    });
    // Every plane that declares a flow gets its driver now (D12, D17): the
    // timers of a flow run with no session open and no model. A plane made
    // after this moment waits for the verb that first asks for its thread.
    for file in plane::PlaneFile::list(&daemon.paths).unwrap_or_default() {
        if plane::flow::FlowFile::load(&file.dir).is_ok_and(|decls| !decls.flows.is_empty()) {
            daemon.plane_open(&file);
        }
    }
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let daemon = Arc::clone(&daemon);
        thread::spawn(move || daemon.client(stream));
    }
    Ok(())
}

/// The socket, 0600 in a 0700 directory; a socket that no daemon answers
/// is taken over, one that answers is another daemon's.
fn bind(runtime: &Path) -> Result<UnixListener, Error> {
    let fail = |path: &Path, source: io::Error| Error::Socket {
        detail: format!("{}: {source}", path.display()),
    };
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(runtime)
        .map_err(|source| fail(runtime, source))?;
    let path = socket_path(runtime);
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            return Err(Error::Running { path });
        }
        std::fs::remove_file(&path).map_err(|source| fail(&path, source))?;
    }
    let listener = UnixListener::bind(&path).map_err(|source| fail(&path, source))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
        .map_err(|source| fail(&path, source))?;
    Ok(listener)
}

struct Daemon {
    /// The daemon's ear for its flows' needs (AGL-118, D18): every holder
    /// of a plane opened here asks its turns through this channel.
    needs: Sender<plane::flow::holder::Need>,
    paths: Paths,
    state: Mutex<State>,
    /// The sessions being loaded from their files, so that one is loaded once
    /// (AGL-125, D1).
    loading: Mutex<HashSet<String>>,
    loaded: Condvar,
    /// D58's gate (AGL-121): one model turn of the flows at a time over
    /// all planes; the mechanical parts are not gated.
    flow_gate: flow::Gate,
}

/// A plane of the daemon (AGL-121, D38): the human's plane (AGL-077) with
/// the sessions of it that are open and its one flow driver (AGL-118, D17),
/// the same thread the CLI verbs and the agent's tool ask.
struct Plane {
    /// Its store: id, name, directories (AGL-077).
    file: plane::PlaneFile,
    /// The sessions of it that are open here.
    sessions: HashSet<String>,
    /// Its driver, made once; the runs of this plane share it (D17).
    holder: plane::flow::holder::Holder,
}

#[derive(Default)]
struct State {
    next: u64,
    clients: HashMap<u64, Client>,
    /// The clients that follow every session (D3).
    everyone: HashSet<u64>,
    sessions: HashMap<String, Entry>,
    /// The planes the daemon holds, by their store (AGL-121, D38): a plane
    /// with a session open, or with its flows driving, is held here.
    planes: HashMap<PathBuf, Plane>,
    /// The questions that wait for their answer, and their client.
    questions: HashMap<u64, Question>,
    /// The wake's pair (AGL-118, D22): (plane store, flow) to the session
    /// its wake woke; the end of that turn carries `turn.end` back.
    flow_wakes: HashMap<(PathBuf, String), String>,
    /// The engines of runs that ended, kept while a run uses their
    /// server (D16): its url, the engine, the store of its record.
    engines: Vec<(String, Engine, PathBuf)>,
    /// The servers an idle stop watches (AGL-120, D2), by url: a server
    /// stops after its `idle` without a turn, any turn's end rewinding it.
    clocks: HashMap<String, Clock>,
    /// The engines' reads of the sessions' prompts (AGL-168): who pushed
    /// whom out, and which pairs were told.
    watch: evict::Watch,
}

impl State {
    /// Holds `file` as a plane (AGL-121, D38) and gives its driver: made
    /// when the plane is first held, and asking its turns of `needs` (D18).
    /// `workdir` is where its states' commands run; the first to hold the
    /// plane says it, as the registry did before (D17).
    fn hold(
        &mut self,
        file: &plane::PlaneFile,
        workdir: Option<PathBuf>,
        needs: &Sender<plane::flow::holder::Need>,
    ) -> plane::flow::holder::Holder {
        if let Some(plane) = self.planes.get(&file.dir) {
            return plane.holder.clone();
        }
        let workdir = workdir
            .or_else(|| file.directories.first().cloned())
            .unwrap_or_else(|| file.dir.clone());
        let holder = plane::flow::holder::Holder::spawn(
            file.dir.clone(),
            workdir,
            Some(needs.clone()),
        );
        self.planes.insert(
            file.dir.clone(),
            Plane {
                file: file.clone(),
                sessions: HashSet::new(),
                holder: holder.clone(),
            },
        );
        holder
    }

    /// The plane held at `dir` (D38): no driver is made by looking.
    fn plane(&self, dir: &Path) -> Option<&Plane> {
        self.planes.get(dir)
    }

    /// The plane the human names `name` (D38).
    fn plane_named(&self, name: &str) -> Option<&Plane> {
        self.planes.values().find(|plane| plane.file.name == name)
    }

    /// The plane `session` runs on, if any (D38).
    fn plane_of(&self, session: &str) -> Option<&Plane> {
        self.planes
            .values()
            .find(|plane| plane.sessions.contains(session))
    }

    /// The session joins its plane, or leaves it (`/new`, a release, D38).
    fn follow(&mut self, dir: &Path, session: &str, open: bool) {
        if let Some(plane) = self.planes.get_mut(dir) {
            if open {
                plane.sessions.insert(session.to_owned());
            } else {
                plane.sessions.remove(session);
            }
        }
    }
}

/// Who a command of the daemon's own is from: no client has this number.
const NO_CLIENT: u64 = 0;

struct Client {
    out: Arc<Mutex<UnixStream>>,
    human: bool,
    lang: Lang,
    pid: u32,
}

/// A question that waits for its answer.
struct Question {
    /// Its session (AGL-125, D7); none while a run opens, when it is the
    /// opening client's.
    asking: Option<Arc<Asking>>,
    /// The clients it was sent to that have not declined it.
    asked: HashSet<u64>,
    kind: Ask,
    text: String,
    tell: Sender<Option<String>>,
}

/// Whose a run's questions are (AGL-125, D7): the opening client's until
/// there is a session, then whoever's hold it.
struct Asking {
    client: u64,
    human: bool,
    /// How long an unwatched question waits (D6, D7); 0, until it is answered.
    idle: Duration,
    stop: Stop,
    /// The session's id, a new one after `/new`.
    session: Mutex<Option<String>>,
}

impl Asking {
    fn session(&self) -> Option<String> {
        self.session.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set_session(&self, id: &str) {
        *self.session.lock().unwrap_or_else(|e| e.into_inner()) = Some(id.to_owned());
    }
}

/// What a question got.
#[derive(Debug, PartialEq)]
enum Said {
    Answer(Option<String>),
    Nobody,
    Unanswered,
}

/// Who sent each command that waits for its end, in their order (D12):
/// a message keeps its text, so that the run's entry of it at a step gap
/// can be told to its sender alone (AGL-141, D3).
struct Origin {
    client: u64,
    /// The message of a `Say`; no other command has one.
    text: Option<String>,
}

/// A session's run in the daemon.
struct Entry {
    /// What the run's commands wait in, shared with the run (AGL-145, D5).
    inbox: Inbox,
    wake: Sender<()>,
    stop: Stop,
    opened: proto::Opened,
    /// The clients that opened it (D12) and those that follow it (D3).
    holders: HashSet<u64>,
    subscribers: HashSet<u64>,
    origins: VecDeque<Origin>,
    busy: bool,
    asking: Arc<Asking>,
    /// When it was last held or last had something to do (AGL-125, D6).
    last: Instant,
    /// The session's events as its run told them, and what its turn is
    /// writing (AGL-126, D10).
    past: plane::Past,
    /// The FSM that saw the server's start of a run of one request: its
    /// first message goes on from it (AGL-046, D10).
    observer: Option<Observer>,
    /// The transcription of its run (D15).
    voice: Arc<Voice>,
    /// The draft server of the live dictation, made once at `open` so that
    /// what it heard is kept between the chunks (AGL-127, D4); none when
    /// the whisper settings name none.
    draft: Option<Arc<Draft>>,
    /// The engine its run launched, if it did (D16), and its record's store.
    engine: Arc<Mutex<Option<Engine>>>,
    project_dir: PathBuf,
    /// The key of its server's idle clock (AGL-120, D2, D6): the engine's
    /// unit, whichever url the session reached it at, else that url.
    clock: String,
    /// The auto `continue` of AGL-142: the moment it fires (D1), how many
    /// stand in this row (D3), and the wait and the ceiling of the session's
    /// settings (D3).
    auto: Option<Instant>,
    auto_row: u32,
    continue_on: ContinueOn,
}

impl Entry {
    /// Puts a command in the run's inbox and wakes its thread; false when
    /// the run is gone (AGL-145, D5).
    fn push(&mut self, command: Command) -> bool {
        self.inbox.push(command);
        self.wake.send(()).is_ok()
    }
}

impl Daemon {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

}

/// A session being loaded; its end wakes those who wait for it.
struct Loading<'a> {
    daemon: &'a Daemon,
    id: String,
}

impl Drop for Loading<'_> {
    fn drop(&mut self) {
        self.daemon.loading().remove(&self.id);
        self.daemon.loaded.notify_all();
    }
}

impl Daemon {
    fn loading(&self) -> MutexGuard<'_, HashSet<String>> {
        self.loading.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Begins to load the session `id`, once another that loads it is done.
    fn load_alone(&self, id: &str) -> Loading<'_> {
        let mut loading = self
            .loaded
            .wait_while(self.loading(), |loading| loading.contains(id))
            .unwrap_or_else(|e| e.into_inner());
        loading.insert(id.to_owned());
        Loading {
            daemon: self,
            id: id.to_owned(),
        }
    }
}

fn write(out: &Mutex<UnixStream>, reply: &Reply) {
    let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
    let _ = proto::send(&mut *out, reply);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use agentlibre_common::testutil::TempDir;

    /// A server's clock is due once its idle passes with no turn on it
    /// A daemon on the stores of `dir`, its user's server at a port where
    /// nothing answers, so that no test reaches a real server.
    pub(super) fn daemon(dir: &TempDir) -> (Paths, PathBuf) {
        let paths = Paths {
            config: dir.0.join("config"),
            data: dir.0.join("data"),
            state: dir.0.join("state"),
            runtime: Some(dir.0.join("run")),
        };
        std::fs::create_dir_all(&paths.config).unwrap();
        std::fs::write(
            paths.settings_file(),
            r#"{ agl, ... }: { server.llama.url = "http://127.0.0.1:9"; }"#,
        )
        .unwrap();
        let socket = socket_path(paths.runtime.as_deref().unwrap());
        let served = paths.clone();
        thread::spawn(move || serve(served));
        for _ in 0..200 {
            if UnixStream::connect(&socket).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        (paths, socket)
    }

    pub(super) struct Client {
        pub(super) out: UnixStream,
        lines: Lines<BufReader<UnixStream>>,
    }

    impl Client {
        pub(super) fn new(socket: &Path, version: u32) -> (Client, Reply) {
            let out = UnixStream::connect(socket).unwrap();
            out.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
            let mut client = Client {
                lines: Lines::new(BufReader::new(out.try_clone().unwrap())),
                out,
            };
            let hello = client.ask(&Request::Hello {
                version,
                human: false,
                lang: "en".into(),
                pid: std::process::id(),
            });
            (client, hello)
        }

        pub(super) fn ask(&mut self, request: &Request) -> Reply {
            proto::send(&mut self.out, request).unwrap();
            self.next()
        }

        /// The reply to `request`, past what is told unasked meanwhile.
        pub(super) fn answer(&mut self, request: &Request) -> Reply {
            let mut reply = self.ask(request);
            while matches!(reply, Reply::Sent { .. } | Reply::Done { .. }) {
                reply = self.next();
            }
            reply
        }

        /// The next reply that is not a line told while a run opens.
        pub(super) fn next(&mut self) -> Reply {
            loop {
                match self.lines.read::<Reply>().unwrap() {
                    Read::Message(Reply::Sent { session, .. }) if session.is_empty() => continue,
                    Read::Message(reply) => return reply,
                    Read::End => panic!("the daemon went"),
                    Read::TooLong => continue,
                }
            }
        }

        /// Whether nothing comes within `ms`: what the daemon does not send
        /// stands as evidence (AGL-142, D3's ceiling).
        pub(super) fn quiet(&mut self, ms: u64) -> bool {
            self.out
                .set_read_timeout(Some(Duration::from_millis(ms)))
                .unwrap();
            let quiet = matches!(
                self.lines.read::<Reply>(),
                Err(error) if matches!(error.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock)
            );
            self.out
                .set_read_timeout(Some(Duration::from_secs(60)))
                .unwrap();
            quiet
        }
    }

    /// A llama-server that is ready and answers no request of a step: a turn
    /// on it goes on until it is stopped. Its url.
    pub(super) fn holding_server() -> String {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                thread::spawn(move || {
                    let mut lines = BufReader::new(stream.try_clone().unwrap());
                    loop {
                        let mut first = String::new();
                        if lines.read_line(&mut first).unwrap_or(0) == 0 {
                            return;
                        }
                        let mut line = String::new();
                        while lines.read_line(&mut line).unwrap_or(0) > 2 {
                            line.clear();
                        }
                        let body = match first.split_whitespace().nth(1).unwrap_or_default() {
                            "/health" => r#"{"status":"ok"}"#,
                            "/props" => r#"{"default_generation_settings":{"n_ctx":16384},"chat_template":""}"#,
                            "/v1/models" => "{}",
                            _ => {
                                thread::sleep(Duration::from_secs(3600));
                                return;
                            }
                        };
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(reply.as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        url
    }

    /// A llama-server that is ready and fails every generation with a 500:
    /// a turn on it ends as the server's failure (AGL-142). Its url.
    pub(super) fn failing_server() -> String {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                thread::spawn(move || {
                    let mut lines = BufReader::new(stream.try_clone().unwrap());
                    loop {
                        let mut first = String::new();
                        if lines.read_line(&mut first).unwrap_or(0) == 0 {
                            return;
                        }
                        let mut line = String::new();
                        while lines.read_line(&mut line).unwrap_or(0) > 2 {
                            line.clear();
                        }
                        let (status, body) = match first.split_whitespace().nth(1).unwrap_or_default() {
                            "/health" => ("200 OK", r#"{"status":"ok"}"#),
                            "/props" => (
                                "200 OK",
                                r#"{"default_generation_settings":{"n_ctx":16384},"chat_template":""}"#,
                            ),
                            "/v1/models" => ("200 OK", "{}"),
                            _ => (
                                "500 Internal Server Error",
                                r#"{"error":{"message":"the model went away"}}"#,
                            ),
                        };
                        let reply = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        if stream.write_all(reply.as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        url
    }
    /// action of the first is a call answered after 300 ms, of the next an
    /// answer; a turn on it ends by itself. Its url.
    pub(super) fn stepping_server() -> String {
        use std::io::{BufRead, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            let call = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let call = std::sync::Arc::clone(&call);
                thread::spawn(move || {
                    let mut lines = BufReader::new(stream.try_clone().unwrap());
                    loop {
                        let mut first = String::new();
                        if lines.read_line(&mut first).unwrap_or(0) == 0 {
                            return;
                        }
                        // The headers to their end, and the body with them.
                        let mut length = 0usize;
                        loop {
                            let mut line = String::new();
                            if lines.read_line(&mut line).unwrap_or(0) == 0 {
                                return;
                            }
                            if line == "\r\n" {
                                break;
                            }
                            if let Some(rest) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                                length = rest.trim().parse().unwrap_or(0);
                            }
                            line.clear();
                        }
                        let mut body = vec![0u8; length];
                        if length != 0 && std::io::Read::read_exact(&mut lines, &mut body).is_err() {
                            return;
                        }
                        let out = match first.split_whitespace().nth(1).unwrap_or_default() {
                            "/health" => r#"{"status":"ok"}"#.to_owned(),
                            "/props" => {
                                r#"{"default_generation_settings":{"n_ctx":16384},"chat_template":""}"#.to_owned()
                            }
                            "/apply-template" => r#"{"prompt":"P"}"#.to_owned(),
                            "/tokenize" => r#"{"tokens":[1,2,3]}"#.to_owned(),
                            _ => {
                                thread::sleep(Duration::from_millis(300));
                                // The action of a step speaks under a
                                // grammar: the first gives the call, the
                                // next the answer; a thinking says its hm.
                                let text =
                                    if String::from_utf8_lossy(&body).contains("\"grammar\"") {
                                        if call.swap(false, std::sync::atomic::Ordering::SeqCst) {
                                            "<tool_call>\\n<function=bash>\\n<parameter=command>\\ntrue\\n</parameter>\\n</function>\\n</tool_call>"
                                        } else {
                                            "Done."
                                        }
                                    } else {
                                        "hm"
                                    };
                                format!(
                                    "data: {{\"content\":\"{text}\"}}\n\ndata: {{\"content\":\"\",\"stop\":true}}\n\n"
                                )
                            }
                        };
                        let reply = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{out}",
                            out.len()
                        );
                        if stream.write_all(reply.as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        url
    }

    pub(super) fn open(dir: &Path, resume: Option<String>) -> Request {
        Request::Open(proto::Open {
            dir: dir.to_string_lossy().into_owned(),
            resume,
            function: None,
            ..proto::Open::default()
        })
    }

    /// A forked daemon has no unit of its own: `DaemonRestart` is refused
    /// (AGL-147, D3), and the refusal stands before any `systemd-run` — a
    /// test's daemon never asks the machine's manager to move anything.
    #[test]
    fn a_forked_daemon_refuses_its_own_restart() {
        let dir = TempDir::new();
        let (_paths, socket) = daemon(&dir);
        let (mut client, _) = Client::new(&socket, proto::VERSION);
        let Reply::Refused { error } = client.ask(&Request::DaemonRestart) else {
            panic!("a forked daemon is no unit to restart")
        };
        assert!(error.contains("unit"), "{error}");
    }
}
