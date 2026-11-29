//! A run on a thread of its own (AGL-075, D7): a surface holds a [`Handle`]
//! that sends the run its [`Command`]s and takes what it [`Sent`] by a
//! channel, the shape of a socket. A message sent while a turn runs enters
//! it at the next step gap (AGL-141, D1); a command of another kind waits
//! for the turn's end. A turn is stopped by the run's stop, which the handle
//! holds too.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};

use super::{Run, Text, Turn};
use crate::agent::{Report, Sink, TurnEnd};
use crate::attach;
use agentlibre_common::media::Pending;
use agentlibre_common::reasoning::ReasoningLevel;
use crate::error::Error;
use agentlibre_forge::memory::MemoryAction;
use crate::phase::Observer;
use crate::session::{Event, Session};
use crate::stop::Stop;

/// What a surface asks of its run.
pub enum Command {
    /// A message and the media it names, at the reasoning level of the
    /// surface (AGL-013). `observer` saw the server's start of a run of one
    /// request, whose context is read (AGL-046, D10); the turn goes on from
    /// there.
    Say {
        message: String,
        attached: Vec<Pending>,
        reasoning: Option<ReasoningLevel>,
        observer: Option<Observer>,
    },
    /// A flow's wake delivered to this session (AGL-121, D44, D55): the
    /// turn opens with a `wake` event, not the human's message, and the
    /// model takes the line behind the runtime prefix.
    Wake {
        flow: String,
        text: String,
        observer: Option<Observer>,
    },
    /// `/remember [--workspace] name | text` (AGL-006; AGL-077, D8).
    Remember { name: String, text: String, workspace: bool },
    /// `/memory remove <name>` once agreed (AGL-060, D7).
    Remove { name: String },
    /// `/memory list`, `/memory show` (AGL-060, D5).
    LookAt(MemoryAction),
    /// `/rename <name>` (AGL-062, D7).
    Rename(String),
    /// `/new`: a new session of the run.
    New,
    /// `/compact`, at the reasoning level of the surface.
    Compact { reasoning: Option<ReasoningLevel> },
    /// Lines of the session's record a surface writes: its commands
    /// (AGL-047, D5).
    Append(Vec<Event>),
    /// The server comes up as the session starts (AGL-046), as a turn: its
    /// lines and its phases are sent, then the context as `Context`; a
    /// server that fails ends the command with its error in `said`.
    Start,
}

/// A command that waits for the run, with the id its clients name it by
/// (AGL-145, D5).
struct Entry {
    id: u64,
    command: Command,
}

#[derive(Default)]
struct Waiting {
    entries: VecDeque<Entry>,
    next: u64,
}

/// The inbox of a run, shared between its thread and the daemon (AGL-145,
/// D5, D7): both see the same waiting commands and name them by the same
/// ids, so a client's panel lists and deletes what the run draws from.
#[derive(Clone, Default)]
pub struct Inbox(Arc<Mutex<Waiting>>);

impl Inbox {
    /// Puts a command at the back; the id it is named by after that.
    pub fn push(&self, command: Command) -> u64 {
        let mut waiting = self.lock();
        waiting.next += 1;
        let id = waiting.next;
        waiting.entries.push_back(Entry { id, command });
        id
    }

    /// Takes the command at the front; none while the inbox is empty.
    fn take(&self) -> Option<Command> {
        self.lock().entries.pop_front().map(|entry| entry.command)
    }

    /// Takes the front command when it is a message of a surface, not a
    /// flow's wake (AGL-141, D3); its text and media.
    fn take_message(&self) -> Option<(String, Vec<Pending>)> {
        let mut waiting = self.lock();
        match waiting.entries.front() {
            Some(Entry { command: Command::Say { observer: None, .. }, .. }) => {
                match waiting.entries.pop_front().map(|entry| entry.command) {
                    Some(Command::Say { message, attached, .. }) => Some((message, attached)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The messages that wait, the oldest first, with their ids (AGL-145, D5).
    pub fn messages(&self) -> Vec<(u64, String)> {
        self.lock()
            .entries
            .iter()
            .filter_map(|entry| match &entry.command {
                Command::Say { message, .. } => Some((entry.id, message.clone())),
                _ => None,
            })
            .collect()
    }

    /// How many messages wait.
    pub fn count(&self) -> usize {
        self.messages().len()
    }

    /// Takes the message of this id out; whether it was there (AGL-145, D5).
    pub fn drop_id(&self, id: u64) -> bool {
        let mut waiting = self.lock();
        let at = waiting
            .entries
            .iter()
            .position(|entry| entry.id == id && matches!(entry.command, Command::Say { .. }));
        match at {
            Some(at) => waiting.entries.remove(at).is_some(),
            None => false,
        }
    }

    /// Takes every message out, and how many went: Ctrl-C clears the inbox
    /// this way (AGL-145, D6).
    pub fn clear(&self) -> usize {
        let mut waiting = self.lock();
        let before = waiting.entries.len();
        waiting
            .entries
            .retain(|entry| !matches!(entry.command, Command::Say { .. }));
        before - waiting.entries.len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The commands' queue of a run, read on the run's thread (AGL-141, D1):
/// between turns the run takes it whole; while a turn runs its step gaps
/// take the messages that came, and the other commands wait for the end.
#[derive(Default)]
pub struct Queue {
    /// The wake of the run's thread: a command came to the inbox (AGL-145, D5).
    wake: Option<Receiver<()>>,
    /// What waits for the run, shared with the daemon (D5).
    inbox: Inbox,
    /// Where the run tells what the inbox holds after a gap took some (D7).
    outbox: Option<Sender<Sent>>,
}

impl Queue {
    /// The inbox the run's commands come on; its thread wakes on `wake`.
    pub fn with_inbox(inbox: Inbox, wake: Receiver<()>) -> Queue {
        Queue { wake: Some(wake), inbox, outbox: None }
    }

    /// The inbox itself, for the daemon that shares it (AGL-145, D5).
    pub fn inbox(&self) -> Inbox {
        self.inbox.clone()
    }

    /// Where a gap tells what the inbox holds (D7).
    pub fn set_outbox(&mut self, outbox: Sender<Sent>) {
        self.outbox = Some(outbox);
    }

    /// The command the run takes next: what waits, else the next wake;
    /// `None` when no one is left to wake it.
    pub fn next_command(&mut self) -> Option<Command> {
        loop {
            if let Some(command) = self.inbox.take() {
                // AGL-145, D7: what the run takes for its own turn leaves
                // the inbox too — a gap told it, this take told nothing,
                // and every client kept the number the push had raised.
                if matches!(command, Command::Say { .. })
                    && let Some(outbox) = &self.outbox
                {
                    let _ = outbox.send(Sent::Report(Report::Inbox(self.inbox.count())));
                }
                return Some(command);
            }
            (self.wake.as_mut()?.recv()).ok()?;
        }
    }

    /// The step gap's take (D1, D3): the leading messages — every message
    /// sent during the turn enters at this one gap; a wake, a slash command
    /// and the rest wait. A stop asked before the gap outranks them: the
    /// turn does not look (D4). What is left of the inbox is told (D7).
    pub fn arrived(&mut self) -> Vec<(String, Vec<Pending>)> {
        if crate::stop::requested() {
            return Vec::new();
        }
        let mut came = Vec::new();
        while let Some(message) = self.inbox.take_message() {
            came.push(message);
        }
        if !came.is_empty() && let Some(outbox) = &self.outbox {
            let _ = outbox.send(Sent::Report(Report::Inbox(self.inbox.count())));
        }
        came
    }
}

impl crate::agent::Feed for Queue {
    fn arrived(&mut self) -> Vec<(String, Vec<Pending>)> {
        Queue::arrived(self)
    }
}

/// What a run sends while it takes a command, and at its end.
pub enum Sent {
    /// What the turn tells (AGL-067, D3).
    Report(Report),
    /// An event the session took that no report tells (AGL-126, D10): for
    /// who holds its past.
    Kept(Event),
    /// A line of the server's start or of the transcription.
    Line(String),
    /// The server answered, with a context of this many tokens.
    Context(usize),
    /// The media of the message are stored: the session's media of each
    /// kind (`attach::media_counts`).
    Stored([u32; 3]),
    /// The turn is over, before its FSM is closed.
    Over,
    /// The command is done.
    Done(Box<Done>),
}

/// The end of a command.
pub struct Done {
    /// A message's turn.
    pub turn: Option<Result<TurnEnd, Error>>,
    /// Why a turn stopped, in the words of its Function (`i18n::repl::stopped`).
    pub why: Option<String>,
    /// What a slash command said; `/new` fails as an error.
    pub said: Option<Result<Text, Error>>,
    /// The session as it is after the command.
    pub session: SessionView,
}

/// What a surface holds of its run's session after a command.
#[derive(Clone, Debug, Default)]
pub struct SessionView {
    pub id: String,
    pub name: Option<String>,
    pub events: Vec<Event>,
    pub outputs: PathBuf,
    /// The state of an unfinished turn (D105).
    pub unfinished: Option<String>,
    /// The media of each kind (`attach::media_counts`).
    pub media: [u32; 3],
}

impl SessionView {
    pub fn of(session: &Session) -> SessionView {
        SessionView {
            id: session.id.clone(),
            name: session.name.clone(),
            events: session.events.clone(),
            outputs: session.outputs_dir(),
            unfinished: session.unfinished().and_then(|turn| turn.state),
            media: attach::media_counts(session),
        }
    }
}

/// The surface's end of a run on its thread. Dropping it ends the thread
/// once its command is done.
pub struct Handle {
    /// What the run's commands wait in, shared with whoever holds the
    /// handle (AGL-145, D5).
    inbox: Inbox,
    wake: Option<Sender<()>>,
    sent: Option<Receiver<Sent>>,
    stop: Stop,
    thread: Option<JoinHandle<()>>,
}

/// A run's handle taken apart (AGL-076): its commands, what it sends and
/// its thread, for a daemon that sends from one thread and listens on
/// another. Dropping the commands ends the thread once its command is done.
pub struct Parts {
    pub inbox: Inbox,
    pub wake: Sender<()>,
    pub sent: Receiver<Sent>,
    pub stop: Stop,
    pub thread: JoinHandle<()>,
}

impl Handle {
    /// The stop of the run's turns.
    pub fn stop(&self) -> &Stop {
        &self.stop
    }

    /// The inbox the run takes its commands from (AGL-145, D5).
    pub fn inbox(&self) -> &Inbox {
        &self.inbox
    }

    /// Sends a command; false when the run's thread is gone.
    pub fn send(&self, command: Command) -> bool {
        self.inbox.push(command);
        self.wake
            .as_ref()
            .is_some_and(|wake| wake.send(()).is_ok())
    }

    /// What the run sent next; `None` when its thread is gone.
    pub fn recv(&self) -> Option<Sent> {
        self.sent.as_ref()?.recv().ok()
    }

    /// What the run sent next, waiting no longer than `at`; `None` when
    /// nothing came and its thread lives still.
    pub fn recv_timeout(&self, at: std::time::Duration) -> Option<Sent> {
        self.sent.as_ref()?.recv_timeout(at).ok()
    }

    /// The handle taken apart.
    pub fn into_parts(mut self) -> Parts {
        Parts {
            inbox: self.inbox.clone(),
            wake: self.wake.take().expect("a handle's wake"),
            sent: self.sent.take().expect("a handle's receiver"),
            stop: self.stop.clone(),
            thread: self.thread.take().expect("a handle's thread"),
        }
    }

    /// Sends `command` and waits for its end; what the run sends before it
    /// goes to `each`. `None` when the run's thread is gone.
    pub fn ask(&self, command: Command, each: &mut dyn FnMut(Sent)) -> Option<Done> {
        if !self.send(command) {
            return None;
        }
        loop {
            match self.recv()? {
                Sent::Done(done) => return Some(*done),
                sent => each(sent),
            }
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.wake.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Run {
    /// The server's start of a session (AGL-046): what the REPL did as it
    /// started, on the run's thread.
    fn start_server(&mut self, forward: &mut Forward) -> Result<(), Error> {
        use crate::engine::ServerProgress;
        use crate::phase::{Observer, PhaseEvent};
        let mut observer = Observer::new();
        observer.attach_between_turns(&self.session);
        let ready = self
            .autostart
            .ensure(&mut |progress| match progress {
                ServerProgress::Starting => observer.enter(PhaseEvent::ServerStart, &mut *forward),
                ServerProgress::Line(line) => {
                    // AGL-103, D2: the server's own line stands in the record.
                    let _ = self
                        .session
                        .append(Event::System { text: line.to_owned(), failed: false });
                    forward.line(line);
                }
            })
            // A fresh-port launch moved the run (AGL-120, D3, D5): apply
            // the url, then take the backend again before its context.
            .and_then(|moved| {
                if let Some(url) = moved {
                    self.autostart.rebind_to(&url)?;
                }
                self.backend = Arc::clone(&self.autostart.llama);
                self.backend.context_size()
            });
        match ready {
            Ok(size) => {
                observer.end(PhaseEvent::Idle, &mut *forward);
                self.context = Some(size);
                forward.context(size);
                Ok(())
            }
            Err(error) => {
                // The start as a session opens is no turn: it ends `Failed`,
                // with no card and no Continue for a session that has
                // nothing to go on with (AGL-135, D2).
                observer.end(PhaseEvent::Failed, &mut *forward);
                Err(error)
            }
        }
    }

    /// Moves the run to a thread of its own (D7).
    pub fn start(self) -> Handle {
        let (wake, woken) = mpsc::channel();
        let (outbox, sent) = mpsc::channel();
        let stop = self.stop.clone();
        let inbox = self.queue.inbox();
        let thread = thread::Builder::new()
            .name(format!("run {}", self.session.id))
            .spawn(move || self.serve(woken, outbox))
            .expect("a thread for the run");
        Handle {
            inbox,
            wake: Some(wake),
            sent: Some(sent),
            stop,
            thread: Some(thread),
        }
    }

    fn serve(mut self, woken: Receiver<()>, outbox: Sender<Sent>) {
        // The run reads its commands through the queue: a step gap takes
        // its messages while a turn runs (AGL-141, D1), and the inbox tells
        // after a gap what is left in it (AGL-145, D7).
        self.queue.wake = Some(woken);
        self.queue.set_outbox(outbox.clone());
        while let Some(command) = self.queue.next_command() {
            // `/new` leaves a session untapped.
            if self.session.tap.is_none() {
                let outbox = outbox.clone();
                self.session.tap = Some(Box::new(move |event| {
                    let _ = outbox.send(Sent::Kept(event));
                }));
            }
            let done = self.take(command, &outbox);
            if outbox.send(Sent::Done(Box::new(done))).is_err() {
                break;
            }
        }
    }

    fn take(&mut self, command: Command, outbox: &Sender<Sent>) -> Done {
        let mut forward = Forward(outbox.clone());
        let (turn, said) = match command {
            Command::Say {
                message,
                attached,
                reasoning,
                observer,
            } => {
                // A stop asked before this turn is forgotten: it stopped
                // the turn it was for (AGL-096, D1).
                self.stop.reset();
                self.reasoning = reasoning;
                let end = match (observer, self.context) {
                    (Some(mut observer), Some(context)) => {
                        self.turn_on(context, &message, None, attached, &mut observer, &mut forward)
                    }
                    _ => self.turn(&message, None, attached, &mut forward),
                };
                (Some(end), None)
            }
            Command::Wake {
                flow,
                text,
                observer,
            } => {
                self.stop.reset();
                let end = match (observer, self.context) {
                    (Some(mut observer), Some(context)) => self.turn_on(
                        context,
                        &text,
                        Some(&flow),
                        Vec::new(),
                        &mut observer,
                        &mut forward,
                    ),
                    _ => self.turn(&text, Some(&flow), Vec::new(), &mut forward),
                };
                (Some(end), None)
            }
            Command::Remember {
                name,
                text,
                workspace,
            } => (None, Some(Ok(self.remember(&name, &text, workspace)))),
            Command::Remove { name } => (None, Some(Ok(self.remove(&name)))),
            Command::LookAt(action) => (None, Some(Ok(self.looked_at(&action)))),
            Command::Rename(name) => (None, Some(Ok(self.rename(&name)))),
            Command::New => (None, Some(self.new_session())),
            Command::Compact { reasoning } => {
                self.stop.reset();
                self.reasoning = reasoning;
                (None, Some(Ok(self.compact(&mut forward))))
            }
            Command::Append(events) => {
                for event in events {
                    let _ = self.session.append(event);
                }
                (None, None)
            }
            Command::Start => {
                let said = self.start_server(&mut forward).err().map(|error| {
                    // AGL-103, D2: a start that failed stands in the record, red.
                    let _ = self.session.append(Event::System {
                        text: error.message(self.lang),
                        failed: true,
                    });
                    Err(error)
                });
                (None, said)
            }
        };
        let why = match &turn {
            Some(Ok(TurnEnd::Stopped(reason))) => {
                Some(crate::i18n::repl::stopped(*reason, &self.function, self.lang))
            }
            _ => None,
        };
        Done {
            turn,
            why,
            said,
            session: SessionView::of(&self.session),
        }
    }
}

/// The surface of a turn on the plane's thread: what it is told goes to the
/// handle.
struct Forward(Sender<Sent>);

impl Sink for Forward {
    fn send(&mut self, report: Report) {
        let _ = self.0.send(Sent::Report(report));
    }
}

impl Turn for Forward {
    fn line(&mut self, line: &str) {
        let _ = self.0.send(Sent::Line(line.to_owned()));
    }

    fn context(&mut self, context: usize) {
        let _ = self.0.send(Sent::Context(context));
    }

    fn stored(&mut self, media: [u32; 3]) {
        let _ = self.0.send(Sent::Stored(media));
    }

    fn over(&mut self) {
        let _ = self.0.send(Sent::Over);
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;
    use crate::agent::Sink;
    use crate::backend::{Backend, Generated, Prompt, Request, Stepped};
    use crate::engine::{Autostart, Others};
    use agentlibre_common::testutil::TempDir;
    use crate::function::Function;
    use agentlibre_common::i18n::Lang;
    use agentlibre_forge::memory::StoreHome;
    use crate::search::NoSearch;
    use crate::session::StopReason;

    /// A server that thinks, then answers; while `hold` is set it writes
    /// until its turn is stopped.
    #[derive(Default)]
    struct Fake {
        hold: AtomicBool,
        calls: AtomicUsize,
        /// It does not say its context, as a server that did not start.
        broken: AtomicBool,
        /// A Ctrl-C came as it started.
        stopped: AtomicBool,
        /// It says it loads to the first ask of its health.
        loading: AtomicBool,
        /// The scripted steps of the step-gap test (AGL-141): a call, then
        /// an answer; the hold keeps a step thinking.
        scripted: AtomicBool,
    }

    impl Backend for Fake {
        fn render(&self, _prompt: &Prompt) -> Result<String, Error> {
            Ok("prompt".into())
        }

        fn generate(
            &self,
            _request: &Request,
            _on_thinking: &mut dyn FnMut(&str),
            _on_text: &mut dyn FnMut(&str),
        ) -> Result<Generated, Error> {
            // As the servers' streams do: the stop is asked before every read.
            loop {
                if crate::stop::requested() {
                    return Err(Error::Common(agentlibre_common::error::Error::Interrupted));
                }
                if !self.hold.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(Generated {
                text: if call.is_multiple_of(2) { "Let me answer." } else { "Done." }.into(),
                stop: crate::backend::Stop::End,
                thinking: None,
                tool_calls: Vec::new(),
                prompt_tokens: None,
                completion_tokens: None,
                prefill: None,
            })
        }

        fn count_tokens(&self, text: &str) -> Result<usize, Error> {
            Ok(text.len())
        }

        fn step(
            &self,
            input: &crate::backend::StepInput<'_>,
            sink: &mut dyn Sink,
        ) -> crate::backend::Step {
            if !self.scripted.load(Ordering::SeqCst) {
                return crate::backend::completion_step(self, input, sink);
            }
            // As the servers' streams do: the stop is asked before every read.
            loop {
                if crate::stop::requested() {
                    return crate::backend::Step {
                        stepped: Err(Error::Common(
                            agentlibre_common::error::Error::Interrupted,
                        )),
                        log: crate::backend::StepLog::default(),
                    };
                }
                if !self.hold.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let stepped = if call == 0 {
                Ok(Stepped::Action(crate::action::Action::Call {
                    text: None,
                    tool: "bash".into(),
                    args: vec![("command".into(), crate::action::Value::Text("true".into()))],
                }))
            } else {
                Ok(Stepped::Action(crate::action::Action::Answer("Done.".into())))
            };
            crate::backend::Step {
                stepped,
                log: crate::backend::StepLog::default(),
            }
        }

        fn context_size(&self) -> Result<usize, Error> {
            if self.stopped.load(Ordering::SeqCst) {
                return Err(Error::Common(agentlibre_common::error::Error::Interrupted));
            }
            if self.broken.load(Ordering::SeqCst) {
                return Err(Error::Said { text: "no server".into() });
            }
            Ok(16384)
        }

        fn health(&self) -> Option<u16> {
            Some(if self.loading.swap(false, Ordering::SeqCst) { 503 } else { 200 })
        }

        fn url(&self) -> &str {
            "http://127.0.0.1:1"
        }
    }

    /// A run on `fake`, its session in `dir`, its server answering.
    fn run(dir: &TempDir, fake: Arc<Fake>) -> Run {
        let cwd = dir.0.join("project");
        std::fs::create_dir_all(&cwd).unwrap();
        let (project, _) = agentlibre_forge::forge::resolve(&dir.0.join("data"), &cwd, Lang::En, true, &|_| {
            Err(agentlibre_forge::Error::Common(agentlibre_common::error::Error::Interrupted))
        })
        .unwrap();
        let function =
            Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
        let sessions = dir.0.join("sessions");
        let session =
            Session::create_run(&sessions, "fixture-minimal", &cwd, Some(&function.snapshot()))
                .unwrap();
        let backend: Arc<dyn Backend + Send + Sync> = fake;
        Run {
            file: None,
            plane_forge: None,
            flows: None,
            function,
            function_name: "fixture-minimal".into(),
            backend: Arc::clone(&backend),
            session,
            sessions_dir: sessions,
            project: project.project.clone(),
            workspace: cwd.clone(),
            context: Some(16384),
            autostart: Autostart {
                llama: backend,
                project,
                effective: Default::default(),
                whisper: Default::default(),
                user_path: dir.0.join("settings.nix"),
                models: dir.0.join("models"),
                path_var: None,
                runtime: None,
                lang: Lang::En,
                others: Others::Refuse,
                engine: Arc::new(Mutex::new(None)),
                units: false,
            },
            lang: Lang::En,
            data: dir.0.join("data"),
            auto_rehome: true,
            reasoning: None,
            image_tokens: 1000,
            search: Box::new(NoSearch),
            memory: Arc::new(StoreHome {
                workspace: cwd,
                auto_rehome: true,
                lang: Lang::En,
            }),
            skills: crate::skills::Skills::default(),
            about: None,
            stop: Stop::new(),
            queue: Queue::default(),
        }
    }

    fn say(message: &str) -> Command {
        Command::Say {
            message: message.into(),
            attached: Vec::new(),
            reasoning: None,
            observer: None,
        }
    }

    #[test]
    fn a_message_is_answered_on_the_planes_thread() {
        let dir = TempDir::new();
        let handle = run(&dir, Arc::default()).start();
        let mut reports = 0;
        let done = handle
            .ask(say("Hello"), &mut |sent| {
                if matches!(sent, Sent::Report(_)) {
                    reports += 1;
                }
            })
            .unwrap();
        assert!(matches!(done.turn, Some(Ok(TurnEnd::Answer(ref text))) if text == "Done."));
        assert!(reports > 0);
        assert!(done.session.events.iter().any(|e| matches!(e, Event::User(text) if text == "Hello")));
    }

    #[test]
    fn what_a_run_sent_is_its_past_each_event_once() {
        // AGL-126, D10: before a command's end gives the whole of it.
        use crate::plane::Past;
        let dir = TempDir::new();
        let run = run(&dir, Arc::default());
        let mut past = Past::of(&run.session.events);
        let handle = run.start();
        let command = |line: &str| {
            Event::Command(crate::session::CommandRun {
                line: line.into(),
                failed: false,
                output: None,
            })
        };
        for sent in [
            say("Hello"),
            Command::Append(vec![command("/a"), command("/b")]),
            Command::New,
            Command::Append(vec![command("/c")]),
            say("Again"),
        ] {
            handle.send(sent);
            loop {
                let sent = handle.recv().unwrap();
                if let Sent::Done(done) = &sent {
                    // `/new` is another session.
                    if done.session.events.is_empty() {
                        past.take(&sent);
                    }
                    assert_eq!(past.events, done.session.events);
                    assert!(past.writing.is_empty());
                    break;
                }
                past.take(&sent);
            }
        }
    }

    #[test]
    fn a_message_whose_server_did_not_start_is_in_the_record() {
        // AGL-125, D2, D9.
        let dir = TempDir::new();
        let fake = Arc::new(Fake::default());
        fake.broken.store(true, Ordering::SeqCst);
        let handle = run(&dir, Arc::clone(&fake)).start();
        let done = handle.ask(say("Hello"), &mut |_| {}).unwrap();
        assert!(matches!(done.turn, Some(Err(Error::Said { .. }))));
        assert_eq!(
            done.session.events,
            [
                Event::User("Hello".into()),
                Event::System { text: "no server".into(), failed: true },
            ]
        );
        fake.stopped.store(true, Ordering::SeqCst);
        let done = handle.ask(say("Again"), &mut |_| {}).unwrap();
        assert_eq!(
            done.session.events[2..],
            [Event::User("Again".into()), Event::Stop(StopReason::Interrupted)]
        );
        // It goes on from there.
        fake.stopped.store(false, Ordering::SeqCst);
        fake.broken.store(false, Ordering::SeqCst);
        let done = handle.ask(say("Now"), &mut |_| {}).unwrap();
        assert!(matches!(done.turn, Some(Ok(TurnEnd::Answer(_)))));
    }

    #[test]
    fn a_server_that_does_not_start_as_a_session_opens_tells_no_stop() {
        // AGL-135, D2: no card with Continue for a session with no turn.
        let dir = TempDir::new();
        let fake = Arc::new(Fake::default());
        fake.broken.store(true, Ordering::SeqCst);
        fake.loading.store(true, Ordering::SeqCst);
        let mut run = run(&dir, fake);
        // A server outside agl that loads: the start is waited for.
        run.autostart.effective.llama_external = Some(true);
        let handle = run.start();
        let mut ends = Vec::new();
        let done = handle
            .ask(Command::Start, &mut |sent| {
                if let Sent::Report(Report::Transition(transition)) = sent {
                    ends.push(transition.event.name());
                }
            })
            .unwrap();
        assert!(matches!(done.said, Some(Err(Error::Said { .. }))));
        assert_eq!(ends.last().map(String::as_str), Some("failed"), "{ends:?}");
    }

    #[test]
    fn each_plane_is_stopped_by_its_own_stop() {
        let dir = TempDir::new();
        let (held, free) = (Arc::new(Fake::default()), Arc::new(Fake::default()));
        held.hold.store(true, Ordering::SeqCst);
        free.hold.store(true, Ordering::SeqCst);
        let (first, second) = (run(&dir, held).start(), run(&dir, free.clone()).start());
        assert!(first.send(say("one")) && second.send(say("two")));
        thread::sleep(Duration::from_millis(50));
        first.stop().request();
        let first_end = loop {
            if let Sent::Done(done) = first.recv().unwrap() {
                break done;
            }
        };
        assert!(matches!(
            first_end.turn,
            Some(Ok(TurnEnd::Stopped(StopReason::Interrupted)))
        ));
        // The other turn goes on: it ends when its server lets it.
        assert!(!second.stop().requested());
        free.hold.store(false, Ordering::SeqCst);
        let second_end = loop {
            if let Sent::Done(done) = second.recv().unwrap() {
                break done;
            }
        };
        assert!(matches!(second_end.turn, Some(Ok(TurnEnd::Answer(_)))));
    }

    #[test]
    fn a_stop_ends_its_turn_and_not_the_next() {
        let dir = TempDir::new();
        let fake = Arc::new(Fake::default());
        fake.hold.store(true, Ordering::SeqCst);
        let handle = run(&dir, fake.clone()).start();
        assert!(handle.send(say("one")));
        thread::sleep(Duration::from_millis(50));
        handle.stop().request();
        let first = loop {
            if let Sent::Done(done) = handle.recv().unwrap() {
                break done;
            }
        };
        assert!(matches!(
            first.turn,
            Some(Ok(TurnEnd::Stopped(StopReason::Interrupted)))
        ));
        fake.hold.store(false, Ordering::SeqCst);
        let second = handle.ask(say("two"), &mut |_| {}).unwrap();
        assert!(matches!(second.turn, Some(Ok(TurnEnd::Answer(_)))));
    }

    #[test]
    fn a_message_sent_while_a_turn_runs_waits_for_its_end() {
        // A turn of one step has no gap past its first: a message that
        // comes after it waits for the turn's end and opens one of its own.
        let dir = TempDir::new();
        let fake = Arc::new(Fake::default());
        fake.hold.store(true, Ordering::SeqCst);
        let handle = run(&dir, fake.clone()).start();
        assert!(handle.send(say("first")));
        // Past the first step's gap: the message cannot enter this turn.
        loop {
            if matches!(handle.recv(), Some(Sent::Report(Report::Prefill))) {
                break;
            }
        }
        assert!(handle.send(say("second")));
        let release = {
            let fake = fake.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(50));
                fake.hold.store(false, Ordering::SeqCst);
            })
        };
        let started = Instant::now();
        let mut ends = Vec::new();
        while ends.len() < 2 {
            if let Sent::Done(done) = handle.recv().unwrap() {
                let users: Vec<String> = done
                    .session
                    .events
                    .iter()
                    .filter_map(|e| match e {
                        Event::User(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect();
                ends.push(users);
            }
        }
        release.join().unwrap();
        assert!(started.elapsed() >= Duration::from_millis(40));
        assert_eq!(ends, [vec!["first".to_owned()], vec!["first".into(), "second".into()]]);
    }

    #[test]
    fn a_message_sent_while_a_turn_runs_enters_at_the_next_gap() {
        // AGL-141, D1, D3: a turn of two steps — a call, an answer. The
        // second message comes while the first step thinks; it stands in
        // the record after the call's result, and the answer goes on with
        // it. No second turn comes: the message has none of its own.
        let dir = TempDir::new();
        let fake = Arc::new(Fake::default());
        fake.hold.store(true, Ordering::SeqCst);
        fake.scripted.store(true, Ordering::SeqCst);
        let handle = run(&dir, fake.clone()).start();
        assert!(handle.send(say("first")));
        // The first step begins its thinking: the message goes now, and
        // the step ends only after it came.
        let mut waiting = false;
        let mut reports = Vec::new();
        let first = loop {
            match handle.recv().unwrap() {
                Sent::Report(Report::Prefill) if !waiting => {
                    assert!(handle.send(say("second")));
                    waiting = true;
                    thread::sleep(Duration::from_millis(50));
                    fake.hold.store(false, Ordering::SeqCst);
                }
                Sent::Report(Report::Event(event)) => reports.push(match event {
                    Event::User(_) => "user",
                    Event::State(_) => "state",
                    Event::Call { .. } => "call",
                    Event::Result { .. } => "result",
                    Event::Answer(_) => "answer",
                    _ => "other",
                }),
                Sent::Done(done) => break done,
                _ => {}
            }
        };
        assert!(matches!(first.turn, Some(Ok(TurnEnd::Answer(_)))));
        // The gap's entry: after the result, before the answer of the same turn.
        assert_eq!(reports, ["user", "state", "call", "result", "user", "answer"]);
        assert!(handle.recv_timeout(Duration::from_millis(100)).is_none(), "no turn of its own");
    }

    #[test]
    fn a_stop_before_the_gap_outranks_a_waiting_message() {
        // AGL-141, D4: Ctrl+Enter stops; the message waits for its own turn.
        let dir = TempDir::new();
        let fake = Arc::new(Fake::default());
        fake.hold.store(true, Ordering::SeqCst);
        fake.scripted.store(true, Ordering::SeqCst);
        let handle = run(&dir, fake.clone()).start();
        assert!(handle.send(say("first")));
        loop {
            if matches!(handle.recv(), Some(Sent::Report(Report::Prefill))) {
                break;
            }
        }
        assert!(handle.send(say("second")));
        handle.stop().request();
        fake.hold.store(false, Ordering::SeqCst);
        let first = loop {
            if let Sent::Done(done) = handle.recv().unwrap() {
                break done;
            }
        };
        assert!(matches!(
            first.turn,
            Some(Ok(TurnEnd::Stopped(StopReason::Interrupted)))
        ));
        assert!(!first.session.events.iter().any(|e| matches!(e, Event::User(t) if t == "second")));
        // The message stands in the inbox: its own turn follows the stop.
        let second = loop {
            if let Sent::Done(done) = handle.recv().unwrap() {
                break done;
            }
        };
        assert!(matches!(second.turn, Some(Ok(TurnEnd::Answer(_)))));
    }

    #[test]
    fn a_message_taken_out_of_the_inbox_never_enters() {
        // AGL-145, D5: what the panel deletes is gone — no entry at a gap,
        // no turn of its own, nothing in the record.
        let dir = TempDir::new();
        let fake = Arc::new(Fake::default());
        fake.hold.store(true, Ordering::SeqCst);
        fake.scripted.store(true, Ordering::SeqCst);
        let handle = run(&dir, fake.clone()).start();
        assert!(handle.send(say("first")));
        loop {
            if matches!(handle.recv(), Some(Sent::Report(Report::Prefill))) {
                break;
            }
        }
        assert!(handle.send(say("second")));
        thread::sleep(Duration::from_millis(30));
        let waiting = handle.inbox().messages();
        assert_eq!(waiting.len(), 1, "the message waits");
        assert_eq!(waiting[0].1, "second");
        assert!(handle.inbox().drop_id(waiting[0].0));
        assert!(handle.inbox().messages().is_empty());
        fake.hold.store(false, Ordering::SeqCst);
        let first = loop {
            if let Sent::Done(done) = handle.recv().unwrap() {
                break done;
            }
        };
        assert!(matches!(first.turn, Some(Ok(TurnEnd::Answer(_)))));
        assert!(!first
            .session
            .events
            .iter()
            .any(|e| matches!(e, Event::User(t) if t == "second")));
        assert!(handle.recv_timeout(Duration::from_millis(100)).is_none(), "no turn of its own");
    }

    #[test]
    fn the_inbox_tells_what_is_left_after_a_gap() {
        // AGL-145, D7: after a gap took the messages, the run tells the
        // count that is left, so every client's number is the inbox's own.
        let dir = TempDir::new();
        let fake = Arc::new(Fake::default());
        fake.hold.store(true, Ordering::SeqCst);
        fake.scripted.store(true, Ordering::SeqCst);
        let handle = run(&dir, fake.clone()).start();
        assert!(handle.send(say("first")));
        loop {
            if matches!(handle.recv(), Some(Sent::Report(Report::Prefill))) {
                break;
            }
        }
        assert!(handle.send(say("second")));
        thread::sleep(Duration::from_millis(30));
        assert_eq!(handle.inbox().count(), 1);
        fake.hold.store(false, Ordering::SeqCst);
        let mut counts = Vec::new();
        loop {
            match handle.recv().unwrap() {
                Sent::Report(Report::Inbox(n)) => counts.push(n),
                Sent::Done(_) => break,
                _ => {}
            }
        }
        assert_eq!(counts, [0], "the gap took the one message");
    }

    #[test]
    fn a_message_taken_for_its_turn_tells_the_empty_inbox() {
        // AGL-145, D7: the push raises every client's number, a gap's take
        // erased it — but a message taken whole for its own turn did not,
        // and the dock kept a waiting one that no longer waited.
        let dir = TempDir::new();
        let fake = Arc::new(Fake::default());
        let handle = run(&dir, fake.clone()).start();
        assert!(handle.send(say("first")));
        let mut counts = Vec::new();
        loop {
            match handle.recv().unwrap() {
                Sent::Report(Report::Inbox(n)) => counts.push(n),
                Sent::Done(_) => break,
                _ => {}
            }
        }
        assert_eq!(counts, [0], "the take for the turn told the emptied inbox");
    }
}
