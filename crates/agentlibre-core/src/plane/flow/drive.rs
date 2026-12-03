//! Driving a flow above the turn (AGL-118, D3, D7; AGL-121, D39): the journal is the truth,
//! so a run is folded from it when it is touched and set down again; what a
//! state does by itself runs here, on the plane's thread. What needs a turn —
//! a `wake` or a review — waits for a session, and `status` says what waits
//! (D6, D7).
//!
//! A flow's commands run in `workdir`, the workspace of the session that
//! asked: a build and a launch are the plane's own, as `action.artifact`
//! points at the plane's builds (D6, D10).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

use crate::action::Outcome;
use crate::error::Error;
use crate::plane::error::Error as PlaneError;
use agentlibre_common::i18n::{m, Lang};
use crate::machine::{Event, Progress};
use crate::plane::{Text, Told};
use agentlibre_common::tr;

use super::act;
use super::journal::{self, Entry, FlowRun};
use super::{Action, FlowDecl, FlowFile, Verb, FLOW_FILE};

/// A command's word to the holder (AGL-121, D35): the flow whose command
/// ended, the number of the start it answers, whether it was a `launch`,
/// and its outcome. The watcher thread of `act` posts it; nothing else
/// writes an exit line (D57).
#[derive(Debug)]
pub struct Word {
    pub flow: String,
    pub seq: u64,
    pub launch: bool,
    pub outcome: Outcome,
}

/// A command running for a flow: the number of its start, and the child
/// whose end sends the word (D35).
struct Running {
    seq: u64,
    child: act::Child,
}

/// The commands the driver has running (AGL-121, D35, D57): a flow's
/// `command` and `launch` start in a process group of their own, off the
/// thread that drove them, and their word comes back as a `Letter::Exited`
/// to the holder. One command per flow: the first event of a state leaves
/// the rest of its actions behind (D9).
pub struct Flight {
    running: HashMap<String, Running>,
    seq: u64,
    post: Arc<dyn Fn(Word) + Send + Sync>,
    /// The plane these commands belong to, for the daemon's log (D37).
    plane_dir: PathBuf,
    /// The daemon's ear, for the log; outside a daemon a dropped error
    /// has no log and only the status line keeps it (D37).
    needs: Option<Sender<super::holder::Need>>,
    /// The driver's last dropped error (D37): `status` shows it as a
    /// warning line, and a clean pass clears it.
    warned: Option<String>,
    /// Per flow, how many journal lines have been looked at for a card
    /// (AGL-146, D1); `started` is the second this driver began, so the
    /// past a restarted daemon folds cards nothing.
    carded: HashMap<String, usize>,
    started: u64,
    dirty: bool,
}

impl Flight {
    /// A flight for the plane `plane_dir`, whose command words go to
    /// `post` and whose dropped errors go to `needs` for the daemon's
    /// log (D37).
    pub fn new(
        plane_dir: PathBuf,
        needs: Option<Sender<super::holder::Need>>,
        post: impl Fn(Word) + Send + Sync + 'static,
    ) -> Flight {
        Flight {
            running: HashMap::new(),
            seq: 0,
            post: Arc::new(post),
            plane_dir,
            needs,
            warned: None,
            carded: HashMap::new(),
            started: journal::now(),
            dirty: false,
        }
    }

    /// Where each flow's journal was last read for a card, and the second
    /// this driver began (AGL-146, D1).
    pub fn cards(&mut self) -> (&mut HashMap<String, usize>, u64) {
        let started = self.started;
        (&mut self.carded, started)
    }

    /// A dropped driver error (AGL-121, D37): to the daemon's log when
    /// the daemon is listening — once per distinct text, so a timer that
    /// keeps falling on the same stone logs once — and kept for `status`
    /// to show until a clean pass clears it.
    pub fn warn(&mut self, text: String) {
        self.dirty = true;
        let fresh = self.warned.as_deref() != Some(text.as_str());
        if fresh && let Some(needs) = &self.needs {
            let _ = needs.send(super::holder::Need::Warn {
                plane_dir: self.plane_dir.clone(),
                text: text.clone(),
            });
        }
        self.warned = Some(text);
    }

    /// The warning line `status` shows beside the place (D37).
    pub fn warning(&self) -> Option<&str> {
        self.warned.as_deref()
    }

    /// A pass that dropped nothing: the thing that broke has mended, and
    /// the warning goes with it (D37).
    pub fn clean_pass(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            self.warned = None;
        }
    }

    /// Whether `flow` has a command running: a `start` then answers its
    /// place instead of running the command again (D35).
    pub fn running(&self, flow: &str) -> bool {
        self.running.contains_key(flow)
    }

    /// Ends `flow`'s command whole (D57): the group goes, and its word
    /// finds nothing — `stop` writes no exit line, the journal keeps
    /// `stopped` alone.
    pub fn kill(&mut self, flow: &str) {
        if let Some(running) = self.running.remove(flow) {
            act::kill(running.child);
        }
    }

    /// Starts `cmd` for `flow` in `dir` and lets its word come back (D35).
    fn start(
        &mut self,
        dir: &Path,
        flow: &str,
        cmd: &str,
        timeout: Duration,
        launch: bool,
    ) -> Result<(), Error> {
        self.seq += 1;
        let seq = self.seq;
        let post = self.post.clone();
        let started = flow.to_owned();
        let child = act::spawn(dir, cmd, timeout, move |outcome| {
            post(Word { flow: started, seq, launch, outcome });
        })?;
        self.running.insert(flow.to_owned(), Running { seq, child });
        Ok(())
    }

    /// Whether the word answers the command still running for its flow: a
    /// stale word — after a `stop`, a `reset`, a move — finds nothing.
    fn accept(&mut self, word: &Word) -> bool {
        match self.running.get(&word.flow) {
            Some(running) if running.seq == word.seq => {
                self.running.remove(&word.flow);
                true
            }
            _ => false,
        }
    }
}

/// The journal's lines `status` shows (D7): the fold answers short, the prose
/// stays in the journal.
const TAIL: usize = 5;

/// The steps one touch of a flow may take: states that hand the run to each
/// other with no outside event in between chase their own tail, and a run
/// that long says the declaration does that (D9). A human bounds it in the
/// file with `max_visits` or `max_steps_total`; this is the wall behind them.
const MAX_WALK: usize = 32;

/// What a state waits for from a session (D6, D9): the plane runs the turn,
/// which is not this layer's to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// `action.wake = "<session>"`: a wake delivered to that session (D6,
    /// D14), with the flow's own line when the declaration gives one.
    Wake {
        session: String,
        text: Option<String>,
    },
    /// `action.review = { function; events; }`: a turn whose answer is one of
    /// `events`, under another Function (D5).
    Review { function: String, events: Vec<String> },
}

/// Where a flow stands, folded from its journal (D3, D7).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// The state's name; `None` when the flow was never started.
    pub state: Option<String>,
    /// Visits of each state, from the first of them (D3).
    pub visits: Vec<(String, u32)>,
    /// A human stopped it; it stays where it stood (D7).
    pub stopped: bool,
    /// What its state waits for (D6).
    pub waiting: Vec<Waiting>,
    /// The journal's last lines, oldest first, in their short form (D7).
    pub tail: Vec<String>,
}

/// Does `verb` of a plane's flows (AGL-118, D2, D7): `agl plane flow` and the
/// agent's `flow` tool, the same verb of the same machine. The declarations
/// are read again every time, so an edited `flow.nix` cannot move a running
/// flow's future transitions without a word — the fold refuses a mismatch
/// (D11). A state's own commands run in `workdir`: inline when `flight` is
/// `None`, and started off the thread when one is given (D35); what needs a
/// turn waits for a session, and the place says what waits (D6, D7).
pub fn run(
    plane_dir: &Path,
    workdir: &Path,
    verb: &Verb,
    lang: Lang,
    flight: Option<&mut Flight>,
) -> Text {
    let decls = match FlowFile::load(plane_dir) {
        Ok(decls) => decls,
        Err(error) => return Text::fault(&error, lang),
    };
    let declared = |name: &str| -> Result<&FlowDecl, String> {
        decls.find(name).ok_or_else(|| {
            tr!(lang, m::FLOW_UNKNOWN, name = name, file = FLOW_FILE).to_string()
        })
    };
    let place_said = |name: &str, result: Result<Place, Error>| match result {
        Ok(place) => Text::told(Told::Output(said(lang, name, &place))),
        Err(error) => Text::fault(&error, lang),
    };
    // A refused verb did not do what was asked: it is a failed one (D2).
    let refused = |text: String| Text {
        lines: vec![Told::Refusal(text.clone())],
        content: Some(text),
        failed: true,
        ..Text::default()
    };
    match verb {
        Verb::List => {
            if decls.flows.is_empty() {
                return Text::told(Told::Notice(
                    tr!(lang, m::FLOW_NONE, file = FLOW_FILE).to_string(),
                ));
            }
            let lines = decls
                .flows
                .iter()
                .map(|decl| match place(decl, plane_dir) {
                    // A list is one line per flow: what it waits for and the
                    // journal's tail are the verb `status` for (D7).
                    Ok(place) => match place.state.as_deref() {
                        Some(state) => {
                            let mark = if place.stopped {
                                format!(" ({})", tr!(lang, m::FLOW_STOPPED))
                            } else {
                                String::new()
                            };
                            format!("{}: {state}{mark}", decl.name())
                        }
                        None => tr!(lang, m::FLOW_NOT_STARTED, name = decl.name()).to_string(),
                    },
                    Err(error) => format!("{}: {}", decl.name(), error.message(lang)),
                })
                .collect::<Vec<_>>()
                .join("\n");
            Text::told(Told::Output(lines))
        }
        Verb::Start { name } => match declared(name) {
            Ok(decl) => place_said(name, start(decl, plane_dir, workdir, flight)),
            Err(text) => refused(text),
        },
        Verb::Stop { name } => match declared(name) {
            Ok(decl) => place_said(name, stop(decl, plane_dir, flight)),
            Err(text) => refused(text),
        },
        Verb::Status { name } => match declared(name) {
            Ok(decl) => place_said(name, place(decl, plane_dir)),
            Err(text) => refused(text),
        },
        // D15, D21: a nudge is a `message` event delivered through the
        // table. The agent's way is bounded state by state by `nudges`;
        // the human's by nothing — the human owns the machine (D7).
        Verb::Message { name, event } | Verb::Nudge { name, event } => match declared(name) {
            Ok(decl) => {
                let at = match place(decl, plane_dir) {
                    Ok(place) => place.state.as_deref().and_then(|state| {
                        decl.states().iter().position(|s| s.name == state)
                    }),
                    Err(error) => return Text::fault(&error, lang),
                };
                if matches!(verb, Verb::Nudge { .. })
                    && !at.is_some_and(|at| decl.nudges(at).iter().any(|n| n == event))
                {
                    let state = at.map_or_else(
                        || "?".to_string(),
                        |at| decl.state_name(at).to_owned(),
                    );
                    return refused(format!("`{event}` is no nudge of `{state}`"));
                }
                settle(plane_dir, workdir, name, Event::Message(event.clone()), None, flight);
                place_said(name, place(decl, plane_dir))
            }
            Err(text) => refused(text),
        },
        Verb::Reset { name } => match declared(name) {
            Ok(decl) => {
                // A reset starts the journal over; a command running for
                // the old run ends whole with it (D57).
                if let Some(flight) = flight {
                    flight.kill(name);
                }
                let file = journal::path(plane_dir, name);
                if let Err(error) = journal::reset(plane_dir, name) {
                    return Text::fault(&error, lang);
                }
                Text::told(Told::Notice(
                    tr!(
                        lang,
                        m::FLOW_RESET,
                        name = name,
                        state = decl.initial(),
                        file = format!("{}.old", file.display())
                    )
                    .to_string(),
                ))
            }
            Err(text) => refused(text),
        },
    }
}

/// A place in the short form `status` answers with (D7): the state, what it
/// waits for, the journal's last lines. The prose stays in the journal.
pub fn said(lang: Lang, name: &str, place: &Place) -> String {
    let Some(state) = place.state.as_deref() else {
        return tr!(lang, m::FLOW_NOT_STARTED, name = name).to_string();
    };
    let mut text = tr!(lang, m::FLOW_AT, name = name, state = state).to_string();
    if place.stopped {
        text.push_str(&format!(" ({})", tr!(lang, m::FLOW_STOPPED)));
    }
    for wait in &place.waiting {
        text.push_str(&format!("\n  {} {}", tr!(lang, m::FLOW_WAITS), text_of(wait)));
    }
    for line in &place.tail {
        text.push_str(&format!("\n  {line}"));
    }
    text
}

/// A thing a state waits for, in one line (D6).
fn text_of(wait: &Waiting) -> String {
    match wait {
        Waiting::Wake { session, .. } => format!("wake {session}"),
        Waiting::Review { function, events } => format!("review {function}: {}", events.join("|")),
    }
}

/// Where `decl` stands in `plane_dir`: the fold of its journal, and what its
/// state waits for (D3). No journal is a flow that has not started.
pub fn place(decl: &FlowDecl, plane_dir: &Path) -> Result<Place, Error> {
    let file = journal::path(plane_dir, decl.name());
    let entries = journal::read(&file)?;
    let Some(last) = entries.last() else {
        return Ok(Place::default());
    };
    let turn = journal::fold(decl, &file, &entries)?;
    let state = turn.state.clone();
    Ok(Place {
        waiting: state.as_deref().map_or_else(Vec::new, |name| waiting_of(decl, name)),
        tail: entries.iter().rev().take(TAIL).rev().map(short).collect(),
        visits: turn.visits,
        stopped: matches!(last, Entry::Stopped { .. }),
        state,
    })
}

/// A wake waiting for its session (D18, D20): the flow it wakes for, the
/// session key as `Open.resume` names one (D9), and the line to send — the
/// declaration's own `text`, or one naming the flow and its state (D14).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wake {
    pub flow: String,
    pub session: String,
    pub text: String,
}

/// What the flows of `plane_dir` stand waiting for a wake (D18, D20): a
/// `wake` whose current visit has no `woke` line, since only a delivery
/// writes one. A stopped flow stands where the human left it (D7), and a
/// declaration that does not load wakes nothing.
pub fn wakeups(plane_dir: &Path) -> Vec<Wake> {
    let mut wakes = Vec::new();
    let Ok(decls) = FlowFile::load(plane_dir) else {
        return wakes;
    };
    for decl in decls.flows.iter() {
        let file = journal::path(plane_dir, decl.name());
        let Ok(entries) = journal::read(&file) else {
            continue;
        };
        let Some((state, entered)) = resting(&entries) else {
            continue;
        };
        let Some(at) = decl
            .states()
            .iter()
            .position(|s| s.name == state)
            .filter(|at| decl.state_name(*at) == state)
        else {
            continue;
        };
        for action in decl.actions(at) {
            let Action::Wake { session, text } = action else { continue };
            // One `wake` per state (D9): a `woke` line after the arrival is
            // this visit's delivery, and the wake is no longer pending.
            if entries[entered + 1..]
                .iter()
                .any(|entry| matches!(entry, Entry::Woke { .. }))
            {
                continue;
            }
            wakes.push(Wake {
                flow: decl.name().to_owned(),
                session: session.clone(),
                text: text.clone().unwrap_or_else(|| {
                    format!(
                        "flow `{}` stands in `{state}`; read `flow status {}`",
                        decl.name(),
                        decl.name()
                    )
                }),
            });
        }
    }
    wakes
}

/// The card of one flow step (AGL-146, D1): the plane and its flow, where
/// the step came from and where it stands, the literal of `action.notify`
/// with its `{flow}`, `{state}`, `{from}`, `{to}` filled, and whether the
/// card insists (`broken`, D3). No words without a literal: the notifier
/// speaks them by its own language (D2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub plane: String,
    pub flow: String,
    pub state: String,
    pub from: Option<String>,
    pub text: Option<String>,
    pub critical: bool,
}

/// The names the states of a flow file rest on (D1): `broken` where a step
/// failed and nothing moves, `done` where a run ended. Both are the plain
/// names of `withRest`, the file's own.
const BROKEN: &str = "broken";
const DONE: &str = "done";

/// What one state asks to be said of it (AGL-146, D1; AGL-148, D1): its
/// literal, or the notifier's own words when it declares `action.notify`
/// without any; `None` when the state says nothing. `broken` and `done`
/// ask on their own.
fn carded(decl: &FlowDecl, state: &str) -> Option<(Option<String>, bool)> {
    let at = decl.states().iter().position(|s| s.name == state)?;
    let mut asks = state == BROKEN || state == DONE;
    let mut text = None;
    for action in decl.actions(at) {
        if let Action::Notify { text: given } = action {
            asks = true;
            text = given.clone();
        }
    }
    asks.then(|| (text, state == BROKEN))
}

/// The cards the journal of `plane_dir` wrote since each flow was last read
/// (AGL-146, D1): a line whose state asks, newest last. A line older than
/// `started` — the second this driver began — is the past a restarted daemon
/// folds and does not announce. A declaration that does not load cards
/// nothing.
pub fn notices(
    plane_dir: &Path,
    marks: &mut HashMap<String, usize>,
    started: u64,
) -> Vec<Notice> {
    let mut cards = Vec::new();
    let Ok(decls) = FlowFile::load(plane_dir) else {
        return cards;
    };
    let plane = plane_dir
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    for decl in decls.flows.iter() {
        let file = journal::path(plane_dir, decl.name());
        let Ok(entries) = journal::read(&file) else {
            continue;
        };
        let seen = marks.remove(decl.name()).unwrap_or(0);
        let mut at = String::new();
        for (i, entry) in entries.iter().enumerate() {
            let (from, into) = match entry {
                Entry::Started { state, .. } => {
                    at = state.clone();
                    (None, at.clone())
                }
                Entry::Event { into, .. } => (Some(at.clone()), into.clone()),
                _ => continue,
            };
            if i < seen || entry.time() < started || from.as_deref() == Some(into.as_str()) {
                continue;
            }
            let Some((text, critical)) = carded(decl, &into) else {
                continue;
            };
            let words = text.map(|words| {
                words
                    .replace("{flow}", decl.name())
                    .replace("{state}", &into)
                    .replace("{to}", &into)
                    .replace("{from}", from.as_deref().unwrap_or(""))
            });
            cards.push(Notice {
                plane: plane.clone(),
                flow: decl.name().to_owned(),
                from,
                state: into,
                critical,
                text: words,
            });
        }
        marks.insert(decl.name().to_owned(), entries.len());
    }
    cards
}
/// Function, the events its answer names, and the state it stands in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub flow: String,
    pub function: String,
    pub events: Vec<String>,
    pub state: String,
}

/// What the flows of `plane_dir` stand waiting for a verdict (D19): a
/// state with `action.review`. No journal line guards the asking — the
/// verdict itself moves the flow and ends it; the holder keeps an in-flight
/// guard so a poke never stacks two turns of the same review (D20).
pub fn reviews(plane_dir: &Path) -> Vec<Review> {
    let mut need = Vec::new();
    let Ok(decls) = FlowFile::load(plane_dir) else {
        return need;
    };
    for decl in decls.flows.iter() {
        let file = journal::path(plane_dir, decl.name());
        let Ok(entries) = journal::read(&file) else {
            continue;
        };
        let Some((state, _)) = resting(&entries) else {
            continue;
        };
        let Some(at) = decl.states().iter().position(|s| s.name == state) else {
            continue;
        };
        for action in decl.actions(at) {
            if let Action::Review { function, events } = action {
                need.push(Review {
                    flow: decl.name().to_owned(),
                    function: function.clone(),
                    events: events.clone(),
                    state: state.to_owned(),
                });
            }
        }
    }
    need
}

/// Carries a verdict to `flow` and lets its states go on (D18, D19): the
/// `review` event with its answer, `note` naming the session that turned.
/// A flow that is gone or unreadable says so to `status`, not here (D11).
pub fn settle(
    plane_dir: &Path,
    workdir: &Path,
    flow: &str,
    event: Event,
    note: Option<String>,
    mut flight: Option<&mut Flight>,
) {
    let decls = match FlowFile::load(plane_dir) {
        Ok(decls) => decls,
        Err(error) => {
            warn(flight, &error);
            return;
        }
    };
    let Some(decl) = decls.find(flow) else {
        return;
    };
    let Ok(mut run) = FlowRun::resume(decl, plane_dir) else {
        return;
    };
    let before = run.state().to_owned();
    if let Err(error) = run.on_event_noted(decl, event, note) {
        warn(flight, &error);
        return;
    }
    // A machine that has left the state of a running command ends it: its
    // word belongs to a state that is no more (D57).
    if run.state() != before && let Some(flight) = flight.as_mut() {
        flight.kill(flow);
    }
    if let Err(error) = walk(decl, &mut run, plane_dir, workdir, flight.as_deref_mut()) {
        warn(flight, &error);
    }
}

/// Where the journal leaves its flow at rest: the state it stands in and
/// the index of the line that entered it — `None` for a flow that never
/// started or that a human stopped (D3, D7). The `into` of a line is read
/// for the guard only; the fold is the law (D11).
fn resting(entries: &[Entry]) -> Option<(&str, usize)> {
    let from = entries
        .iter()
        .rposition(|entry| matches!(entry, Entry::Started { .. }))?;
    let Entry::Started { state, .. } = &entries[from] else {
        return None;
    };
    let mut at = state.as_str();
    let mut entered = from;
    for (i, entry) in entries.iter().enumerate().skip(from + 1) {
        if let Entry::Event { into, .. } = entry {
            at = into;
            entered = i;
        }
    }
    if matches!(entries.last(), Some(Entry::Stopped { .. })) {
        return None;
    }
    Some((at, entered))
}

/// Starts `decl` or goes on with it (D2, D3), running what its states do by
/// themselves (D5, D10). A state whose actions need a turn ends the run, and
/// the place says what it waits for (D6); the limit of the whole run stops it
/// for good, and the journal keeps that too (D33).
pub fn start(
    decl: &FlowDecl,
    plane_dir: &Path,
    workdir: &Path,
    flight: Option<&mut Flight>,
) -> Result<Place, Error> {
    let file = journal::path(plane_dir, decl.name());
    let mut run = FlowRun::resume(decl, plane_dir)?;
    // A stop is not a wall: `start` moves the flow again from where it stood,
    // and the journal says so (D7).
    if matches!(journal::read(&file)?.last(), Some(Entry::Stopped { .. })) {
        run.restart()?;
    }
    walk(decl, &mut run, plane_dir, workdir, flight)
}

/// A dropped driver error (AGL-121, D37): to the log through the flight;
/// a driver with no flight has no thread of its own and nowhere to drop.
fn warn(flight: Option<&mut Flight>, error: &Error) {
    if let Some(flight) = flight {
        flight.warn(error.message(Lang::En));
    }
}

/// Turns the machine as far as its own kind goes (D5, D10): a state's command
/// and launch run, their exits move it; a state whose actions need a turn, or
/// no actions at all, ends the walk, and the place says what it waits for (D6).
/// With a `flight` the command is started off the thread and the walk ends
/// where it stands, waiting for the command's word (D35).
fn walk(
    decl: &FlowDecl,
    run: &mut FlowRun,
    plane_dir: &Path,
    workdir: &Path,
    mut flight: Option<&mut Flight>,
) -> Result<Place, Error> {
    for _ in 0..MAX_WALK {
        let at = index(decl, run.state());
        // The state's actions in the order they are declared; the first event
        // that moves the machine leaves the rest of them behind (D9).
        let mut moved = false;
        for action in decl.actions(at) {
            let event = match action {
                Action::Command { cmd, timeout } | Action::Launch { cmd, timeout } => {
                    let launch = matches!(action, Action::Launch { .. });
                    match flight.as_mut() {
                        // A command already running: the walk stands with
                        // it until its word comes (D35).
                        Some(f) if f.running(decl.name()) => return place(decl, plane_dir),
                        Some(f) => {
                            f.start(workdir, decl.name(), cmd, *timeout, launch)?;
                            return place(decl, plane_dir);
                        }
                        None => Some(if launch {
                            Event::Launch(act::run(workdir, cmd, *timeout)?)
                        } else {
                            Event::Exit(act::run(workdir, cmd, *timeout)?)
                        }),
                    }
                }
                // An artifact is pointed at; a `wake` and a review are turns
                // of a session (D6, D10); a card is neither and moves
                // nothing — the journal scan of `notices` says it (AGL-146, D2).
                Action::Artifact { .. }
                | Action::Review { .. }
                | Action::Wake { .. }
                | Action::Notify { .. } => None,
                // `action.engine = "restart"` (AGL-147, D2): the engines go
                // by the name the daemon gave them, and their word moves
                // the state as a command's does. No session ends with them:
                // the engine lives its own life until asked (AGL-120, D2).
                Action::Engine | Action::Park => Some(Event::Exit(stop_engines())),
            };
            let Some(event) = event else { continue };
            // The limit of the whole run ends it where it stands (D33).
            if run.on_event(decl, event)? == Progress::StepLimit {
                return place(decl, plane_dir);
            }
            moved = run.state() != decl.state_name(at);
            if moved {
                break;
            }
        }
        if !moved {
            return place(decl, plane_dir);
        }
    }
    // The states handed the run to each other `MAX_WALK` times with no
    // outside event between: the declaration has no end, and the human has
    // to bound it (D9).
    Err(PlaneError::File {
        path: journal::path(plane_dir, decl.name()),
        detail: format!(
            "`{}`: {MAX_WALK} steps in a row without an event from outside; give a state `max_visits` or the flow `max_steps_total`",
            decl.name()
        ),
    }
    .into())
}

/// Stops every active engine unit (AGL-147, D2): the names are the
/// daemon's own — `agl-engine-*` — and the word is theirs: `ok` when all
/// stopped. A machine with no engine running answers `ok` too: the ask
/// was for the new weights, and there are none to keep.
fn stop_engines() -> Outcome {
    use crate::engine::{active_units, systemctl};
    match active_units() {
        Ok(units) if units.iter().all(|unit| systemctl(&["stop", unit]).is_ok()) => Outcome::Ok,
        _ => Outcome::Fail,
    }
}

/// Fires every flow whose `timer` has run out (D9, D16): a state's timer
/// counts from the second of the flow's last journal line — the second it
/// came to rest where it stands — and `timer` moves it as any event does,
/// the states it lands on going on by themselves (D5). A stopped flow stands
/// where the human left it (D7); a fold that refuses says so to `status`,
/// not here (D11). The names of the flows whose timers fired come back.
pub fn tick(plane_dir: &Path, workdir: &Path, mut flight: Option<&mut Flight>) -> Vec<String> {
    let mut fired = Vec::new();
    // A declaration that does not load ticks nothing; the next look tries
    // again once the human mends it.
    let decls = match FlowFile::load(plane_dir) {
        Ok(decls) => decls,
        Err(error) => {
            warn(flight.as_deref_mut(), &error);
            return fired;
        }
    };
    for decl in decls.flows.iter() {
        let file = journal::path(plane_dir, decl.name());
        let Ok(entries) = journal::read(&file) else { continue };
        let Some(last) = entries.last() else { continue };
        if matches!(last, Entry::Stopped { .. }) {
            continue;
        }
        // A fold that refuses says so to `status` (D11) and once to the
        // log (D37); the timer of the other flows goes on.
        let turn = match journal::fold(decl, &file, &entries) {
            Ok(turn) => turn,
            Err(error) => {
                warn(flight.as_deref_mut(), &error);
                continue;
            }
        };
        let Some(state) = turn.state else { continue };
        let at = index(decl, &state);
        let Some(due) = decl.timer(at) else { continue };
        if journal::now().saturating_sub(last.time()) < due.as_secs() {
            continue;
        }
        let Ok(mut run) = FlowRun::resume(decl, plane_dir) else { continue };
        let before = run.state().to_owned();
        let _ = run.on_event(decl, Event::Timer);
        // A timer that moved the machine off a running command ends it (D57).
        if run.state() != before && let Some(flight) = flight.as_mut() {
            flight.kill(decl.name());
        }
        if let Err(error) = walk(decl, &mut run, plane_dir, workdir, flight.as_deref_mut()) {
            warn(flight.as_deref_mut(), &error);
        }
        fired.push(decl.name().to_owned());
    }
    fired
}

/// A human stopped the flow (D7): the journal keeps where it stood. A
/// command running for it ends whole with the stop (D57); its word finds
/// nothing and writes no exit line.
pub fn stop(decl: &FlowDecl, plane_dir: &Path, flight: Option<&mut Flight>) -> Result<Place, Error> {
    if let Some(flight) = flight {
        flight.kill(decl.name());
    }
    let run = FlowRun::resume(decl, plane_dir)?;
    run.stop()?;
    place(decl, plane_dir)
}

/// Carries a command's word to its flow (AGL-121, D35): the journal's exit
/// or launch line, and the states that go on by themselves. A word from a
/// command the machine has left — stopped, reset, moved on — is dropped:
/// `stop` writes `stopped` alone, no exit line (D57).
pub fn ended(plane_dir: &Path, workdir: &Path, word: Word, flight: &mut Flight) {
    if !flight.accept(&word) {
        return;
    }
    // A declaration that does not load says so to `status`, not here (D11).
    let Ok(decls) = FlowFile::load(plane_dir) else {
        return;
    };
    let Some(decl) = decls.find(&word.flow) else {
        return;
    };
    let Ok(mut run) = FlowRun::resume(decl, plane_dir) else {
        return;
    };
    let event = if word.launch {
        Event::Launch(word.outcome)
    } else {
        Event::Exit(word.outcome)
    };
    match run.on_event(decl, event) {
        Ok(Progress::Continue) => {}
        // The limit of the whole run ends it where the exit left it (D33).
        Ok(Progress::StepLimit) => return,
        Err(error) => {
            warn(Some(flight), &error);
            return;
        }
    }
    if let Err(error) = walk(decl, &mut run, plane_dir, workdir, Some(&mut *flight)) {
        warn(Some(&mut *flight), &error);
    }
}

/// What the state `name` asks of a session (D6).
fn waiting_of(decl: &FlowDecl, name: &str) -> Vec<Waiting> {
    let at = index(decl, name);
    decl.actions(at)
        .iter()
        .filter_map(|action| match action {
            Action::Wake { session, text } => Some(Waiting::Wake {
                session: session.clone(),
                text: text.clone(),
            }),
            Action::Review { function, events } => Some(Waiting::Review {
                function: function.clone(),
                events: events.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// One line of a journal in the short form `status` shows (D7).
fn short(entry: &Entry) -> String {
    match entry {
        Entry::Started { state, .. } => format!("started {state}"),
        Entry::Event { name, detail, into, .. } => match detail {
            Some(detail) => format!("{name}.{detail} -> {into}"),
            None => format!("{name} -> {into}"),
        },
        Entry::Stopped { state, .. } => format!("stopped {state}"),
        Entry::Woke { session, .. } => format!("woke {session}"),
    }
}

/// The index of the state `name`; a journal names only states of its flow.
fn index(decl: &FlowDecl, name: &str) -> usize {
    decl.states()
        .iter()
        .position(|s| s.name == name)
        .expect("a state of the flow")
}
