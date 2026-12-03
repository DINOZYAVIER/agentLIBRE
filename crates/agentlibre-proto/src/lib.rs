//! agentLIBRE's protocol (AGL-076): what a client says to the daemon and
//! what the daemon tells it, one line of JSON a message (D8), on the
//! daemon's socket (D7). It has no dependency on agentLIBRE's core (D2): a
//! client — the terminal, the chat, a bridge, a client on another computer
//! later — links it alone.
//!
//! A client says [`Request`]s; the daemon answers each with a [`Reply`] in
//! the order they came, but `stop` and `answer`, which have none, and sends
//! besides, unasked, what the sessions it
//! subscribed to do ([`Reply::Sent`], [`Reply::Done`]) and the questions of
//! the planes it opened ([`Reply::Question`]).

use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};

pub mod base64;
mod names;
mod wire;

pub use wire::*;

/// The protocol's version, in `hello` (D9).
pub const VERSION: u32 = 1;

/// The daemon's socket below agentLIBRE's runtime directory (D7).
pub const SOCKET: &str = "agl.sock";

/// What a client asks (D10, D13, D15).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum Request {
    /// The first request: the client's version, whether a human answers
    /// the planes' questions (D11), and the language of what is said.
    Hello {
        version: u32,
        human: bool,
        lang: String,
        /// The client's process, for a bridge to find its window.
        pid: u32,
    },
    /// A session's plane: made or resumed, and started (D10).
    Open(Open),
    /// The sessions the daemon holds.
    Sessions,
    /// What a session does, or every session's with none (D3).
    Subscribe { session: Option<String> },
    /// A message and its media, at a reasoning level (D14).
    Say {
        session: String,
        message: String,
        attached: Vec<Attached>,
        reasoning: Option<String>,
    },
    /// The running turn stopped, as Ctrl-C does.
    Stop { session: String },
    /// `/remember name | text`; `workspace`, the workspace's memory in a
    /// plane (AGL-077, D8).
    Remember {
        session: String,
        name: String,
        text: String,
        workspace: bool,
    },
    /// `/memory remove <name>`, agreed.
    Remove { session: String, name: String },
    /// `/memory list`, `/memory show <name>`.
    Look { session: String, look: Look },
    Rename { session: String, name: String },
    /// A new session on the plane; the reply names it.
    New { session: String },
    Compact {
        session: String,
        reasoning: Option<String>,
    },
    /// The messages that wait in the session's run inbox, with the ids
    /// their clients name them by (AGL-145, D5): the answer is `Inbox`.
    Queue { session: String },
    /// Takes messages out of that inbox (AGL-145, D5): `One` by its id,
    /// `All` as Ctrl-C does; the answer is the new `Inbox`.
    Unqueue { session: String, target: UnqueueTarget },
    /// The lines of a client's own commands, for the session's record
    /// (D13).
    Record {
        session: String,
        lines: Vec<CommandLine>,
    },
    /// The REPL's terminal went away: an `end` of its own kind, not a
    /// `/quit` the human typed (AGL-154, D1, D2).
    End {
        session: String,
        reason: EndReason,
    },
    /// An audio's text (D15), by the whisper of the session `session`
    /// (AGL-136, D1).
    Transcribe {
        session: String,
        audio: Attached,
        /// The tail of the text heard before the audio, when it is the
        /// rest of a live dictation (AGL-169, D5).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prompt: Option<String>,
    },
    /// The answer to a plane's question (D11); `None`, no answer.
    Answer { question: u64, answer: Option<String> },
    /// The daemon's own restart (AGL-147, D3): its unit moves and its
    /// clients wait it out; refused when the daemon has no unit to move.
    /// One road for the flow's state, the human's `agl restart` and the
    /// agent's ask; nothing of it touches the engine (D2).
    DaemonRestart,
    /// The client no longer holds the session (D12).
    Close { session: String },
    /// A session's past: its events (AGL-073, D10).
    History { session: String },
    /// A verb of a plane's flows (AGL-118, D13, D17): `agl plane flow`,
    /// run on that plane's thread, answered with what the flow's place says.
    Flow { plane: String, verb: FlowVerb },
    /// The past sessions, the newest first, at most `limit` (AGL-126, D9):
    /// of the project of `dir`, or of `plane`; with neither, every one's.
    Past {
        dir: Option<String>,
        plane: Option<String>,
        limit: usize,
    },
    /// The planes the directory `dir` is in (AGL-126, D1); with `name`, the
    /// plane of that name alone, refused when there is none.
    Planes { dir: String, name: Option<String> },
    /// The Functions of a run in `dir` and `plane`, as `open` names them
    /// (AGL-126, D1).
    Functions { dir: String, plane: Option<String> },
    /// A verb of one of those Functions (AGL-126, D3).
    Function {
        dir: String,
        plane: Option<String>,
        verb: FunctionVerb,
    },
}

/// What `Unqueue` takes (AGL-145, D5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum UnqueueTarget {
    /// The one message of this id; refused when the inbox has no such id.
    One { id: u64 },
    /// Every message that waits.
    All,
}

/// A message of a run's inbox, as `Queue` lists them (AGL-145, D5).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxMessage {
    /// The id the run gave the message; `Unqueue` names it.
    pub id: u64,
    /// The text of the message; its media are not listed.
    pub text: String,
}

/// A verb of a Function, as on the command line (AGL-126, D12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "snake_case")]
pub enum FunctionVerb {
    /// Its source and the file a run loads it from.
    Show { name: String },
    /// Whether it loads and its model fits the settings.
    Check { name: String },
    /// A copy of `from` in the workspace's `functions/`.
    New { name: String, from: String },
    /// Its file goes; a built-in has none to delete.
    Delete { name: String },
}

/// A verb of a flow, as on the command line (AGL-118, D2, D7). `start`
/// moves the machine, `stop` and `reset` are the human's outside it,
/// `status` and `list` read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "snake_case")]
pub enum FlowVerb {
    List,
    Start { name: String },
    Stop { name: String },
    Status { name: String },
    Reset { name: String },
    /// Deliver `message.<event>` to a flow (AGL-118, D15, D21).
    Message { name: String, event: String },
}

/// What `open` names (D10): as on the command line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Open {
    /// The directory of the run, the workspace of a new session.
    pub dir: String,
    pub plane: Option<String>,
    /// `last`, a name, an id or the start of one.
    pub resume: Option<String>,
    pub function: Option<String>,
    pub reasoning: Option<String>,
    /// `--yes`: agree to a restart without asking (D11).
    pub yes: bool,
    /// One request (`-p`): the server comes up before the session is made.
    pub one_request: bool,
    /// Whether the server comes up as the session starts (the REPL's
    /// `repl.start_server`, AGL-046).
    pub start_server: bool,
}

/// What `look` looks at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    List,
    Show { name: String },
}

/// What the daemon answers and sends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Hello { version: u32, pid: u32 },
    /// A request refused, in the client's language.
    Refused { error: String },
    /// A request done that has nothing else to say.
    Ok,
    Opened(Opened),
    Sessions { sessions: Vec<SessionInfo> },
    /// The audio's text and, when whisper heard it, its words with their
    /// times within the audio (AGL-169, D3).
    Transcribed {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        words: Vec<Word>,
    },
    /// What a flow verb answered (AGL-118, D2, D7), of the plane named (AGL-121,
    /// D39): `Text`, and its wire tag `text`.
    Text { plane: String, said: Text },
    /// A session's events, its past (AGL-073, D10): those of the turn that
    /// runs too, each before what the session sends next (AGL-126, D10).
    History {
        session: String,
        events: Vec<Event>,
        /// The phases of its steps and their times.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        transitions: Vec<PhaseTime>,
        /// What the turn that runs is writing.
        #[serde(default, skip_serializing_if = "Writing::is_empty")]
        writing: Writing,
    },
    Past { sessions: Vec<PastSession> },
    Planes { planes: Vec<String> },
    Functions { functions: Vec<FunctionEntry> },
    Function(FunctionView),
    /// What a subscribed session does (D3).
    Sent { session: String, sent: Sent },
    /// The end of a command of a subscribed session; `yours` when this
    /// client sent the command (D12: the commands of two clients queue).
    Done {
        session: String,
        done: Done,
        yours: bool,
    },
    /// The messages that wait in a session's run inbox (AGL-145, D5), the
    /// oldest first; the answer to `Queue` and to `Unqueue`.
    Inbox {
        session: String,
        entries: Vec<InboxMessage>,
    },
    /// A `Say` that came while a turn ran entered it at the next step gap
    /// (AGL-141, D1, D3): the message has no turn of its own, so the
    /// client that sent it hears this instead of a `Done`; the turn's
    /// `Done` comes to its own sender at the turn's end.
    Entered {
        session: String,
    },
    /// A plane's question to the client that opened it (D11).
    Question {
        question: u64,
        session: String,
        ask: Ask,
        text: String,
    },
}

/// A plane's question (D11).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// Yes or no: the answer `y`/`yes` agrees.
    Yes,
    /// A line: a folder of weights (AGL-039, D24).
    Line,
}

/// A session as `open` made or resumed it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Opened {
    pub session: SessionView,
    /// Whether the session existed before (D126).
    pub resumed: bool,
    pub function: String,
    pub workspace: String,
    pub server_url: String,
    /// The server's context, when it answered at the start.
    pub context: Option<usize>,
    pub reasoning: Option<String>,
}

/// A word whisper heard, from `start_ms` to `end_ms` of the audio sent
/// (AGL-169, D3).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub start_ms: u32,
    pub end_ms: u32,
}

/// A session the daemon holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    pub name: Option<String>,
    pub plane: Option<String>,
    pub workspace: String,
    pub function: String,
    /// The processes of the clients that hold it, for a bridge to find
    /// their windows.
    pub pids: Vec<u32>,
    pub busy: bool,
}

/// What a turn is writing (AGL-126, D10): the pieces it sent that no event
/// holds yet.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Writing {
    pub thinking: String,
    pub text: String,
}

impl Writing {
    pub fn is_empty(&self) -> bool {
        self.thinking.is_empty() && self.text.is_empty()
    }
}

/// A phase of a step of the past and its time (AGL-126, D1): a `transition`
/// line of the session's file, its names the file's.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhaseTime {
    pub turn: usize,
    pub step: usize,
    pub from: String,
    pub to: String,
    pub event: String,
    pub ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
}

/// A past session (AGL-126, D9): what `agl --resume` lists of it, and where
/// it was.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PastSession {
    pub id: String,
    pub time: String,
    pub name: Option<String>,
    /// The first line of its first message, short.
    pub first: String,
    pub workspace: String,
    /// The plane its header names.
    pub plane: Option<String>,
}

/// A Function of the list (AGL-126).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionEntry {
    pub name: String,
    /// The source a run loads it from.
    pub source: FunctionSource,
    /// The sources of the same name it hides.
    pub shadows: Vec<FunctionSource>,
    /// The kind of its server, as the settings name it.
    pub kind: String,
    pub model: Option<String>,
    pub description: Option<String>,
    /// Why it does not load, instead of the kind and the model.
    pub error: Option<String>,
    /// The Function a run there loads by the settings.
    pub current: bool,
}

/// Where a Function is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FunctionSource {
    Plane,
    Workspace,
    User,
    BuiltIn,
}

/// What a verb of a Function says (AGL-126): the file, its text of `show`,
/// its load of `check`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionView {
    pub name: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load: Option<FunctionLoad>,
}

/// What a Function that loads runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionLoad {
    pub kind: String,
    pub model: Option<String>,
    pub context: Option<u32>,
}

/// A connection's lines. `new` reads with no limit, as the clients of
/// the daemon do; `with_limit` reads as the daemon does, whose limit of
/// `LINE_LIMIT` answers a longer line with `Refused` and keeps the
/// connection (AGL-121, D27, D54).
pub struct Lines<R> {
    reader: R,
    line: String,
    limit: Option<usize>,
}

/// The longest request line the daemon takes: enough for a base64 audio
/// pass (AGL-121, D27).
pub const LINE_LIMIT: usize = 32 << 20;

/// The read of one line (AGL-121, D27, D54).
#[derive(Debug)]
pub enum Read<T> {
    /// A message.
    Message(T),
    /// A line over the limit: read to its newline and dropped; the
    /// answer is `Refused`, the connection stays (D54).
    TooLong,
    /// The end of the stream.
    End,
}

impl<R: BufRead> Lines<R> {
    pub fn new(reader: R) -> Lines<R> {
        Lines {
            reader,
            line: String::new(),
            limit: None,
        }
    }

    /// Lines read with a longest line of `limit` (D27).
    pub fn with_limit(reader: R, limit: usize) -> Lines<R> {
        Lines {
            limit: Some(limit),
            ..Lines::new(reader)
        }
    }

    /// The next message; `End` at the end. A line that is not a message
    /// is an error of kind `InvalidData`. Over a limit, a longer line is
    /// read to its newline, dropped, and told `TooLong` (AGL-121, D54).
    pub fn read<T: for<'de> Deserialize<'de>>(&mut self) -> io::Result<Read<T>> {
        self.line.clear();
        match self.limit {
            None => {
                if self.reader.read_line(&mut self.line)? == 0 {
                    return Ok(Read::End);
                }
            }
            Some(limit) => {
                let mut bytes: Vec<u8> = Vec::new();
                let mut over = false;
                loop {
                    let chunk = self.reader.fill_buf()?;
                    if chunk.is_empty() {
                        break;
                    }
                    let nl = chunk.iter().position(|b| *b == b'\n');
                    if over {
                        // Past the limit: consume whole chunks to the newline,
                        // storing nothing — the read must keep moving (AGL-174).
                        match nl {
                            Some(n) => {
                                self.reader.consume(n + 1);
                                break;
                            }
                            None => {
                                let len = chunk.len();
                                self.reader.consume(len);
                            }
                        }
                        continue;
                    }
                    let room = (limit + 1).saturating_sub(bytes.len());
                    match nl {
                        Some(n) => {
                            let take = (n + 1).min(room);
                            bytes.extend_from_slice(&chunk[..take]);
                            self.reader.consume(n + 1);
                            over |= take < n + 1;
                            break;
                        }
                        None => {
                            let len = chunk.len();
                            let take = len.min(room);
                            bytes.extend_from_slice(&chunk[..take]);
                            self.reader.consume(take);
                            over = take < len;
                        }
                    }
                }
                if bytes.is_empty() && !over {
                    return Ok(Read::End);
                }
                if over {
                    return Ok(Read::TooLong);
                }
                self.line = String::from_utf8(bytes)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            }
        }
        serde_json::from_str(self.line.trim_end())
            .map(Read::Message)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// The next line as it came, unparsed, without the limit; `None` at
    /// the end. For one who passes the daemon's lines on without reading
    /// them, as the bridge does (AGL-121, D31; D54: the clients read
    /// with no limit).
    pub fn read_raw(&mut self) -> io::Result<Option<String>> {
        self.line.clear();
        if self.reader.read_line(&mut self.line)? == 0 {
            return Ok(None);
        }
        Ok(Some(self.line.trim_end().to_owned()))
    }
}

/// Writes `message` as one line.
pub fn send<T: Serialize>(writer: &mut impl Write, message: &T) -> io::Result<()> {
    let mut line = serde_json::to_string(message).map_err(io::Error::other)?;
    line.push('\n');
    writer.write_all(line.as_bytes())?;
    writer.flush()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod fixtures;
