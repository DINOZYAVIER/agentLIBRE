//! The protocol's contract with the apps (AGL-083, D16): every request and
//! reply, and every form of what they carry, written to
//! `fixtures/requests.jsonl` and `fixtures/replies.jsonl`, one line each,
//! as the daemon sends them. These tests check that the files are what the
//! types write; AglKit's tests, on the Mac, decode them. With
//! `AGENTLIBRE_WRITE_FIXTURES=1` the tests write the files instead.
//!
//! The `*_name` functions name every variant without a wildcard: a variant
//! added to the protocol breaks the build here until it has its line.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use super::*;

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(name)
}

/// The lines of `messages`, checked against the file, or written to it.
fn check<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(name: &str, messages: &[T]) {
    let mut out = Vec::new();
    for message in messages {
        send(&mut out, message).unwrap();
    }
    let text = String::from_utf8(out).unwrap();
    for (line, message) in text.lines().zip(messages) {
        assert_eq!(&serde_json::from_str::<T>(line).unwrap(), message, "{line}");
    }
    let file = path(name);
    if std::env::var_os("AGENTLIBRE_WRITE_FIXTURES").is_some() {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, &text).unwrap();
        return;
    }
    let on_disk = fs::read_to_string(&file).unwrap_or_default();
    if on_disk != text {
        let first = on_disk.lines().zip(text.lines()).position(|(a, b)| a != b);
        panic!(
            "{} is not what the types write (first differing line: {:?}); \
             run the tests with AGENTLIBRE_WRITE_FIXTURES=1 and check the diff",
            file.display(),
            first.map(|index| index + 1),
        );
    }
}

fn session_view() -> SessionView {
    SessionView {
        id: "20261117-120000-ab12".into(),
        name: Some("bridge".into()),
        plane: Some("work".into()),
        outputs: "/home/u/.local/share/agentLIBRE/p/outputs/20261117-120000-ab12".into(),
        unfinished: None,
        media: [1, 0, 2],
    }
}

fn audio() -> Attached {
    Attached {
        number: 1,
        kind: MediaKind::Audio,
        name: "voice.m4a".into(),
        ext: "m4a".into(),
        base64: base64::encode(b"\0\0\0\x18ftypM4A "),
    }
}

fn requests() -> Vec<Request> {
    vec![
        Request::Hello {
            version: VERSION,
            human: true,
            lang: "ru".into(),
            pid: 4242,
        },
        Request::Open(Open {
            dir: "/home/u/repos/p".into(),
            plane: Some("work".into()),
            resume: Some("20261117-120000-ab12".into()),
            function: None,
            reasoning: Some("high".into()),
            yes: false,
            one_request: false,
            start_server: true,
        }),
        Request::Sessions,
        Request::Subscribe { session: None },
        Request::Subscribe {
            session: Some("20261117-120000-ab12".into()),
        },
        Request::Say {
            session: "20261117-120000-ab12".into(),
            message: "привет\nи «кавычки»".into(),
            attached: vec![audio()],
            reasoning: None,
        },
        Request::Stop { session: "s".into() },
        Request::Remember {
            session: "s".into(),
            name: "n".into(),
            text: "t".into(),
            workspace: true,
        },
        Request::Remove {
            session: "s".into(),
            name: "n".into(),
        },
        Request::Look {
            session: "s".into(),
            look: Look::List,
        },
        Request::Look {
            session: "s".into(),
            look: Look::Show { name: "n".into() },
        },
        Request::Rename {
            session: "s".into(),
            name: "n".into(),
        },
        Request::New { session: "s".into() },
        Request::Compact {
            session: "s".into(),
            reasoning: Some("low".into()),
        },
        Request::Record {
            session: "s".into(),
            lines: vec![CommandLine {
                line: "/status".into(),
                failed: false,
                output: None,
            }],
        },
        Request::Transcribe {
            session: "s".into(),
            audio: audio(),
            prompt: None,
        },
        Request::Transcribe {
            session: "s".into(),
            audio: audio(),
            prompt: Some("и дальше".into()),
        },
        Request::Queue { session: "s".into() },
        Request::Unqueue {
            session: "s".into(),
            target: UnqueueTarget::One { id: 7 },
        },
        Request::Unqueue {
            session: "s".into(),
            target: UnqueueTarget::All,
        },
        Request::End {
            session: "s".into(),
            reason: EndReason::Hup,
        },
        Request::DaemonRestart,
        Request::Answer {
            question: 3,
            answer: Some("y".into()),
        },
        Request::Answer {
            question: 4,
            answer: None,
        },
        Request::Close { session: "s".into() },
        Request::History { session: "s".into() },
        Request::Flow {
            plane: "work".into(),
            verb: FlowVerb::List,
        },
        Request::Flow {
            plane: "work".into(),
            verb: FlowVerb::Start { name: "build".into() },
        },
        Request::Flow {
            plane: "work".into(),
            verb: FlowVerb::Stop { name: "build".into() },
        },
        Request::Flow {
            plane: "work".into(),
            verb: FlowVerb::Status { name: "build".into() },
        },
        Request::Flow {
            plane: "work".into(),
            verb: FlowVerb::Reset { name: "build".into() },
        },
        Request::Flow {
            plane: "work".into(),
            verb: FlowVerb::Message {
                name: "build".into(),
                event: "go".into(),
            },
        },
        Request::Past {
            dir: Some("/home/u/repos/p".into()),
            plane: None,
            limit: 20,
        },
        Request::Past {
            dir: None,
            plane: Some("work".into()),
            limit: 5,
        },
        Request::Planes {
            dir: "/home/u/repos/p".into(),
            name: Some("work".into()),
        },
        Request::Functions {
            dir: "/home/u/repos/p".into(),
            plane: None,
        },
        Request::Function {
            dir: "/home/u/repos/p".into(),
            plane: Some("work".into()),
            verb: FunctionVerb::Show { name: "coder".into() },
        },
        Request::Function {
            dir: "/home/u/repos/p".into(),
            plane: None,
            verb: FunctionVerb::Check { name: "coder".into() },
        },
        Request::Function {
            dir: "/home/u/repos/p".into(),
            plane: None,
            verb: FunctionVerb::New {
                name: "twin".into(),
                from: "coder".into(),
            },
        },
        Request::Function {
            dir: "/home/u/repos/p".into(),
            plane: None,
            verb: FunctionVerb::Delete { name: "twin".into() },
        },
    ]
}

fn request_name(request: &Request) -> &'static str {
    match request {
        Request::Hello { .. } => "hello",
        Request::Open(_) => "open",
        Request::Sessions => "sessions",
        Request::Subscribe { .. } => "subscribe",
        Request::Say { .. } => "say",
        Request::Stop { .. } => "stop",
        Request::Remember { .. } => "remember",
        Request::Remove { .. } => "remove",
        Request::Look { .. } => "look",
        Request::Rename { .. } => "rename",
        Request::New { .. } => "new",
        Request::Compact { .. } => "compact",
        Request::Record { .. } => "record",
        Request::Transcribe { .. } => "transcribe",
        Request::Answer { .. } => "answer",
        Request::Close { .. } => "close",
        Request::History { .. } => "history",
        Request::Queue { .. } => "queue",
        Request::Unqueue { .. } => "unqueue",
        Request::End { .. } => "end",
        Request::DaemonRestart => "daemon_restart",
        Request::Flow { .. } => "flow",
        Request::Past { .. } => "past",
        Request::Planes { .. } => "planes",
        Request::Functions { .. } => "functions",
        Request::Function { .. } => "function",
    }
}

const REQUESTS: usize = 26;

fn events() -> Vec<Event> {
    vec![
        Event::User("что в этой папке?".into()),
        Event::Wake {
            flow: "build".into(),
            text: "the build is red".into(),
        },
        Event::State("plan".into()),
        Event::Thinking("let me look".into()),
        Event::Call {
            text: Some("let me look".into()),
            call: ToolCall {
                id: "c1".into(),
                name: "bash".into(),
                args: vec![("command".into(), Value::Text("ls".into())), ("timeout".into(), Value::Int(-5))],
            },
            summary: Some("ls".into()),
        },
        Event::Call {
            text: None,
            call: ToolCall {
                id: "c2".into(),
                name: "read".into(),
                args: vec![],
            },
            summary: None,
        },
        Event::Result {
            id: "c1".into(),
            outcome: Outcome::Ok,
            content: "Cargo.toml\ncrates".into(),
        },
        Event::Result {
            id: "c2".into(),
            outcome: Outcome::Fail,
            content: "no such file".into(),
        },
        Event::Result {
            id: "c3".into(),
            outcome: Outcome::Timeout,
            content: String::new(),
        },
        Event::Result {
            id: "c4".into(),
            outcome: Outcome::Interrupted,
            content: String::new(),
        },
        Event::Forge {
            name: "agl-083".into(),
            kind: ForgeKind::Created,
            section: None,
        },
        Event::Forge {
            name: "agl-083".into(),
            kind: ForgeKind::Edited,
            section: Some("Progress".into()),
        },
        Event::Forge {
            name: "agl-083".into(),
            kind: ForgeKind::Appended,
            section: Some("Progress".into()),
        },
        Event::Forge {
            name: "agl-083".into(),
            kind: ForgeKind::Removed,
            section: None,
        },
        Event::Forge {
            name: "agl-083".into(),
            kind: ForgeKind::StatusChanged,
            section: None,
        },
        Event::Forge {
            name: "agl-083".into(),
            kind: ForgeKind::Renamed,
            section: None,
        },
        Event::Answer("**Готово**: `ls` показал две записи.".into()),
        Event::CutOff(CutOff {
            limit: 4096,
            thinking: Some(1024),
            discarded: 12,
            call: true,
        }),
        Event::CutOff(CutOff {
            limit: 4096,
            thinking: None,
            discarded: 0,
            call: false,
        }),
        Event::Stir {
            attempt: 1,
            error: "not JSON".into(),
        },
        Event::Stop(StopReason::StepLimit),
        Event::Stop(StopReason::ContextFull),
        Event::Stop(StopReason::ServerError),
        Event::Stop(StopReason::Interrupted),
        Event::Stop(StopReason::StirLimit),
        Event::End(EndReason::Eof),
        Event::End(EndReason::Eio),
        Event::End(EndReason::Hup),
        Event::Memory {
            name: "editor".into(),
            kind: MemoryKind::Added,
            text: Some("helix".into()),
        },
        Event::Memory {
            name: "editor".into(),
            kind: MemoryKind::Edited,
            text: Some("vim".into()),
        },
        Event::Memory {
            name: "editor".into(),
            kind: MemoryKind::Removed,
            text: None,
        },
        Event::Media(Media {
            kind: MediaKind::Image,
            number: 1,
            sha256: "ab".repeat(32),
            ext: "png".into(),
            name: "screen.png".into(),
            transcript: None,
            frames: vec![],
        }),
        Event::Media(Media {
            kind: MediaKind::Video,
            number: 1,
            sha256: "cd".repeat(32),
            ext: "mp4".into(),
            name: "clip.mp4".into(),
            transcript: Some("hello".into()),
            frames: vec![
                Frame {
                    at: 0.0,
                    sha256: "ef".repeat(32),
                },
                Frame {
                    at: 2.5,
                    sha256: "01".repeat(32),
                },
            ],
        }),
        Event::Media(Media {
            kind: MediaKind::Audio,
            number: 2,
            sha256: "23".repeat(32),
            ext: "m4a".into(),
            name: "voice.m4a".into(),
            transcript: Some("привет".into()),
            frames: vec![],
        }),
        Event::Compact {
            summary: "the bridge is done".into(),
            question: Some("what next?".into()),
        },
        Event::Compact {
            summary: "s".into(),
            question: None,
        },
        Event::Command(CommandLine {
            line: "/status".into(),
            failed: true,
            output: Some("no server".into()),
        }),
        Event::System {
            text: "llama-server: loading".into(),
            failed: false,
        },
        Event::System {
            text: "the session pushed another out of the engine".into(),
            failed: true,
        },
    ]
}

fn event_name(event: &Event) -> &'static str {
    match event {
        Event::User(_) => "user",
        Event::State(_) => "state",
        Event::Thinking(_) => "thinking",
        Event::Call { .. } => "call",
        Event::Result { .. } => "result",
        Event::Forge { .. } => "forge",
        Event::Answer(_) => "answer",
        Event::CutOff(_) => "cut_off",
        Event::Stir { .. } => "stir",
        Event::Stop(_) => "stop",
        Event::Memory { .. } => "memory",
        Event::Media(_) => "media",
        Event::Compact { .. } => "compact",
        Event::Command(_) => "command",
        Event::Wake { .. } => "wake",
        Event::End(_) => "end",
        Event::System { .. } => "system",
    }
}

const EVENTS: usize = 17;

fn phases() -> Vec<Phase> {
    vec![
        Phase::Ready,
        Phase::StartingServer,
        Phase::Transcribing,
        Phase::Prefill,
        Phase::Thinking,
        Phase::Writing,
        Phase::Running("bash".into()),
        Phase::Compacting,
        Phase::Retry { attempt: 2, max: 3 },
    ]
}

fn phase_events() -> Vec<PhaseEvent> {
    vec![
        PhaseEvent::ServerStart,
        PhaseEvent::Transcribe,
        PhaseEvent::StepStart,
        PhaseEvent::FirstThinking,
        PhaseEvent::FirstText,
        PhaseEvent::ToolStart { tool: "bash".into() },
        PhaseEvent::ToolEnd(Outcome::Ok),
        PhaseEvent::CompactStart,
        PhaseEvent::Compacted,
        PhaseEvent::CompactFailed,
        PhaseEvent::CutOff,
        PhaseEvent::Stir { attempt: 1, max: 3 },
        PhaseEvent::Answer,
        PhaseEvent::Stop(StopReason::Interrupted),
        PhaseEvent::Failed,
        PhaseEvent::Idle,
    ]
}

fn reports() -> Vec<Report> {
    let mut reports: Vec<Report> = events().into_iter().map(Report::Event).collect();
    reports.extend([
        Report::Prefill,
        Report::Thinking("hm".into()),
        Report::ThinkingDone,
        Report::ActionStarted,
        Report::ActionText("{\"tool\":".into()),
        Report::Stirred {
            attempt: 1,
            max: 3,
            error: "not JSON".into(),
        },
        Report::Compacting,
        Report::Compacted,
        Report::CompactFailed,
        Report::ContextUsed(5123),
        Report::Decoded(17),
        Report::PromptProgress(PromptProgress {
            total: 6000,
            cache: 4000,
            processed: 1500,
            time_ms: 820,
        }),
        Report::PromptRead(Prefill {
            tokens: 2000,
            ms: 912.5,
        }),
        Report::StepStarted(StepRecord {
            state: "plan".into(),
            prompt_sha256: "45".repeat(32),
            prompt_tokens: 6000,
            think: true,
            think_budget: 2048,
            action_budget: 512,
            context: 32768,
            stirred: false,
            reasoning: "high".into(),
        }),
        Report::Inbox(2),
        Report::Auto(30),
        Report::Auto(0),
    ]);
    // Every phase as `from`, every event of a phase as `event`.
    let phases = phases();
    for (index, event) in phase_events().into_iter().enumerate() {
        reports.push(Report::Transition(Transition {
            from: phases[index % phases.len()].clone(),
            to: phases[(index + 1) % phases.len()].clone(),
            event,
            micros: 1500 + index as u64,
            violation: index == 0,
        }));
    }
    reports
}

fn report_name(report: &Report) -> &'static str {
    match report {
        Report::Event(_) => "event",
        Report::Prefill => "prefill",
        Report::Thinking(_) => "thinking",
        Report::ThinkingDone => "thinking_done",
        Report::ActionStarted => "action_started",
        Report::ActionText(_) => "action_text",
        Report::Stirred { .. } => "stirred",
        Report::Compacting => "compacting",
        Report::Compacted => "compacted",
        Report::CompactFailed => "compact_failed",
        Report::ContextUsed(_) => "context_used",
        Report::Decoded(_) => "decoded",
        Report::PromptProgress(_) => "prompt_progress",
        Report::PromptRead(_) => "prompt_read",
        Report::StepStarted(_) => "step_started",
        Report::Transition(_) => "transition",
        Report::Inbox(_) => "inbox",
        Report::Auto(_) => "auto",
    }
}

const REPORTS: usize = 18;

fn text() -> Text {
    Text {
        lines: vec![
            Told::Output("o".into()),
            Told::Notice("n".into()),
            Told::Refusal("r".into()),
            Told::Fault("f".into()),
            Told::Pending("p".into()),
        ],
        memory: Some(MemoryWrite {
            name: "editor".into(),
            kind: MemoryKind::Added,
            text: Some("helix".into()),
        }),
        content: Some("c".into()),
        failed: false,
        interrupted: true,
        record_error: Some("e".into()),
    }
}

fn replies() -> Vec<Reply> {
    let id = "20261117-120000-ab12";
    let sent = |sent: Sent| Reply::Sent {
        session: id.into(),
        sent,
    };
    let done = |done: Done, yours: bool| Reply::Done {
        session: id.into(),
        done,
        yours,
    };
    let mut replies = vec![
        Reply::Hello { version: VERSION, pid: 1234 },
        Reply::Refused {
            error: "нет такой сессии".into(),
        },
        Reply::Ok,
        Reply::Opened(Opened {
            session: session_view(),
            resumed: true,
            function: "coder".into(),
            workspace: "/home/u/repos/p".into(),
            server_url: "http://127.0.0.1:8080".into(),
            context: Some(32768),
            reasoning: Some("high".into()),
        }),
        Reply::Opened(Opened {
            session: SessionView {
                unfinished: Some("plan".into()),
                ..SessionView::default()
            },
            ..Opened::default()
        }),
        Reply::Sessions {
            sessions: vec![
                SessionInfo {
                    id: id.into(),
                    name: Some("bridge".into()),
                    plane: Some("work".into()),
                    workspace: "/home/u/repos/p".into(),
                    function: "coder".into(),
                    pids: vec![100, 200],
                    busy: true,
                },
                SessionInfo {
                    id: "20261116-090000-cd34".into(),
                    workspace: "/home/u".into(),
                    function: "chat".into(),
                    ..SessionInfo::default()
                },
            ],
        },
        Reply::Sessions { sessions: vec![] },
        Reply::Transcribed {
            text: "что в этой папке?".into(),
            words: vec![
                Word {
                    text: "что".into(),
                    start_ms: 0,
                    end_ms: 320,
                },
                Word {
                    text: " в".into(),
                    start_ms: 320,
                    end_ms: 410,
                },
            ],
        },
        Reply::Transcribed {
            text: String::new(),
            words: vec![],
        },
        Reply::History {
            session: id.into(),
            events: events(),
            transitions: vec![
                PhaseTime {
                    turn: 1,
                    step: 1,
                    from: "prefill".into(),
                    to: "thinking".into(),
                    event: "first_thinking".into(),
                    ms: 912,
                    tokens: Some(2000),
                    tool: None,
                },
                PhaseTime {
                    turn: 1,
                    step: 1,
                    from: "running".into(),
                    to: "prefill".into(),
                    event: "tool_end".into(),
                    ms: 40,
                    tokens: None,
                    tool: Some("bash".into()),
                },
            ],
            writing: Writing {
                thinking: "and then".into(),
                text: "**Гот".into(),
            },
        },
        Reply::History {
            session: id.into(),
            events: vec![],
            transitions: vec![],
            writing: Writing::default(),
        },
        Reply::Text {
            plane: "work".into(),
            said: text(),
        },
        Reply::Past {
            sessions: vec![
                PastSession {
                    id: id.into(),
                    time: "2026-11-17 12:00".into(),
                    name: Some("bridge".into()),
                    first: "что в этой папке?".into(),
                    workspace: "/home/u/repos/p".into(),
                    plane: Some("work".into()),
                },
                PastSession {
                    id: "20261116-090000-cd34".into(),
                    time: "2026-11-16 09:00".into(),
                    name: None,
                    first: "hi".into(),
                    workspace: "/home/u".into(),
                    plane: None,
                },
            ],
        },
        Reply::Planes {
            planes: vec!["work".into()],
        },
        Reply::Functions {
            functions: vec![
                FunctionEntry {
                    name: "coder".into(),
                    source: FunctionSource::Plane,
                    shadows: vec![FunctionSource::User, FunctionSource::BuiltIn],
                    kind: "strata".into(),
                    model: Some("qwen".into()),
                    description: Some("writes code".into()),
                    error: None,
                    current: true,
                },
                FunctionEntry {
                    name: "broken".into(),
                    source: FunctionSource::Workspace,
                    shadows: vec![],
                    kind: String::new(),
                    model: None,
                    description: None,
                    error: Some("no model".into()),
                    current: false,
                },
            ],
        },
        Reply::Function(FunctionView {
            name: "coder".into(),
            path: "/home/u/.config/agentLIBRE/functions/coder.nix".into(),
            text: Some("{ }".into()),
            load: Some(FunctionLoad {
                kind: "strata".into(),
                model: Some("qwen".into()),
                context: Some(32768),
            }),
        }),
        Reply::Function(FunctionView {
            name: "twin".into(),
            path: "/home/u/repos/p/functions/twin.nix".into(),
            text: None,
            load: None,
        }),
        Reply::Inbox {
            session: id.into(),
            entries: vec![
                InboxMessage {
                    id: 7,
                    text: "и ещё".into(),
                },
                InboxMessage {
                    id: 8,
                    text: "stop after this".into(),
                },
            ],
        },
        Reply::Inbox {
            session: id.into(),
            entries: vec![],
        },
        Reply::Entered { session: id.into() },
    ];
    replies.extend(reports().into_iter().map(|report| sent(Sent::Report(report))));
    replies.extend([
        sent(Sent::Line("llama-server: loading".into())),
        sent(Sent::Context(32768)),
        sent(Sent::Stored([1, 0, 2])),
        sent(Sent::Over),
        sent(Sent::Flow(FlowNotice {
            plane: "work".into(),
            flow: "build".into(),
            state: "broken".into(),
            from: Some("check".into()),
            text: Some("build broken".into()),
            critical: true,
        })),
        sent(Sent::Notice("two sessions push each other out of the engine".into())),
        done(
            Done {
                turn: Some(Ok(TurnEnd::Answer("**Готово**".into()))),
                why: None,
                said: None,
                session: session_view(),
            },
            true,
        ),
        done(
            Done {
                turn: Some(Ok(TurnEnd::Stopped(StopReason::Interrupted))),
                why: Some("interrupted".into()),
                said: None,
                session: session_view(),
            },
            false,
        ),
        done(
            Done {
                turn: Some(Err("the server did not answer".into())),
                why: None,
                said: None,
                session: session_view(),
            },
            true,
        ),
        done(
            Done {
                turn: None,
                why: None,
                said: Some(Ok(text())),
                session: session_view(),
            },
            true,
        ),
        done(
            Done {
                turn: None,
                why: None,
                said: Some(Err("no store".into())),
                session: SessionView::default(),
            },
            false,
        ),
        Reply::Question {
            question: 1,
            session: id.into(),
            ask: Ask::Yes,
            text: "restart? [y/N]".into(),
        },
        Reply::Question {
            question: 2,
            session: id.into(),
            ask: Ask::Line,
            text: "the folder of the weights:".into(),
        },
    ]);
    replies
}

fn reply_name(reply: &Reply) -> &'static str {
    match reply {
        Reply::Hello { .. } => "hello",
        Reply::Refused { .. } => "refused",
        Reply::Ok => "ok",
        Reply::Opened(_) => "opened",
        Reply::Sessions { .. } => "sessions",
        Reply::Transcribed { .. } => "transcribed",
        Reply::History { .. } => "history",
        Reply::Sent { .. } => "sent",
        Reply::Done { .. } => "done",
        Reply::Question { .. } => "question",
        Reply::Text { .. } => "text",
        Reply::Past { .. } => "past",
        Reply::Planes { .. } => "planes",
        Reply::Functions { .. } => "functions",
        Reply::Function(_) => "function",
        Reply::Inbox { .. } => "inbox",
        Reply::Entered { .. } => "entered",
    }
}

const REPLIES: usize = 17;

fn sent_name(sent: &Sent) -> &'static str {
    match sent {
        Sent::Report(_) => "report",
        Sent::Line(_) => "line",
        Sent::Context(_) => "context",
        Sent::Stored(_) => "stored",
        Sent::Over => "over",
        Sent::Flow(_) => "flow",
        Sent::Notice(_) => "notice",
    }
}

const SENTS: usize = 7;

fn names<T>(items: &[T], name: fn(&T) -> &'static str) -> BTreeSet<&'static str> {
    items.iter().map(name).collect()
}

#[test]
fn every_variant_has_its_line() {
    assert_eq!(names(&requests(), request_name).len(), REQUESTS);
    assert_eq!(names(&replies(), reply_name).len(), REPLIES);
    assert_eq!(names(&events(), event_name).len(), EVENTS);
    assert_eq!(names(&reports(), report_name).len(), REPORTS);
    let sents: Vec<Sent> = replies()
        .into_iter()
        .filter_map(|reply| match reply {
            Reply::Sent { sent, .. } => Some(sent),
            _ => None,
        })
        .collect();
    assert_eq!(names(&sents, sent_name).len(), SENTS);
}

#[test]
fn the_requests_fixture_is_what_the_types_write() {
    check("requests.jsonl", &requests());
}

#[test]
fn the_replies_fixture_is_what_the_types_write() {
    check("replies.jsonl", &replies());
}
