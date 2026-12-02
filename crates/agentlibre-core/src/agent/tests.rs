use std::cell::RefCell;
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;

use super::*;
use crate::action::{self, Outcome, Value};
use crate::backend::{Generated, StructuredCall};
use crate::function::tests::{CODER, function, function_on};
use agentlibre_common::testutil::TempDir;
use crate::session::Event;
use crate::tools::ToolResult;

/// A backend that replays scripted generations.
struct Script {
    outputs: RefCell<VecDeque<Generated>>,
    /// The texts that are generations, for `count_tokens` (AGL-012).
    generated: Vec<String>,
    prompts: RefCell<Vec<String>>,
    /// Token counts to give in turn, then `tokens`.
    counts: RefCell<VecDeque<usize>>,
    tokens: usize,
    /// Whether each rendered prompt carried any thinking.
    thinking: RefCell<Vec<bool>>,
    /// The system message of each rendered prompt.
    systems: RefCell<Vec<String>>,
    /// The reasoning level of each rendered prompt (AGL-043 F16).
    reasonings: RefCell<Vec<Option<ReasoningLevel>>>,
    /// The server's media marker, if it has a projector (AGL-014).
    marker: Option<String>,
    /// Whether the model hears an audio itself (AGL-014, D19).
    hears: bool,
    /// The user texts of each rendered prompt, joined.
    users: RefCell<Vec<String>>,
    /// The media each generation was sent with.
    uploads: RefCell<Vec<Vec<String>>>,
    /// The texts of the runtime messages of each rendered prompt, in order.
    runtimes: RefCell<Vec<Vec<String>>>,
    /// The kinds of the messages of each rendered prompt, in order.
    orders: RefCell<Vec<Vec<&'static str>>>,
    /// The runtime messages of each structured generation (AGL-030, D9).
    structured: RefCell<Vec<Vec<String>>>,
    /// Whether it takes a step the way the stirred mode does (AGL-067, D6).
    stirred: std::cell::Cell<bool>,
}

impl Script {
    fn new(outputs: &[(&str, Stop)]) -> Script {
        Script {
            outputs: RefCell::new(
                outputs
                    .iter()
                    .map(|(text, stop)| {
                        Generated::plain(
                            text.to_string(),
                            match stop {
                                Stop::End => Stop::End,
                                Stop::Limit => Stop::Limit,
                                Stop::Word(w) => Stop::Word(w.clone()),
                            },
                        )
                    })
                    .collect(),
            ),
            generated: outputs.iter().map(|(text, _)| text.to_string()).collect(),
            prompts: RefCell::new(Vec::new()),
            counts: RefCell::new(VecDeque::new()),
            tokens: 100,
            thinking: RefCell::new(Vec::new()),
            systems: RefCell::new(Vec::new()),
            reasonings: RefCell::new(Vec::new()),
            marker: Some("<__media_TEST__>".into()),
            hears: false,
            users: RefCell::new(Vec::new()),
            uploads: RefCell::new(Vec::new()),
            runtimes: RefCell::new(Vec::new()),
            orders: RefCell::new(Vec::new()),
            structured: RefCell::new(Vec::new()),
            stirred: std::cell::Cell::new(false),
        }
    }

    /// A script of structured generations (AGL-030, D9).
    fn structured(outputs: Vec<Generated>) -> Script {
        let script = Script::new(&[]);
        *script.outputs.borrow_mut() = outputs.into_iter().collect();
        script
    }

    fn with_counts(mut self, counts: &[usize]) -> Script {
        self.counts = RefCell::new(counts.iter().copied().collect());
        self
    }
}

impl Backend for Script {
    fn stirred(&self) -> bool {
        self.stirred.get()
    }

    fn step(
        &self,
        input: &crate::backend::StepInput<'_>,
        sink: &mut dyn Sink,
    ) -> crate::backend::Step {
        if self.stirred.get() {
            crate::backend::structured_step(self, input, sink)
        } else {
            crate::backend::completion_step(self, input, sink)
        }
    }

    fn render(&self, prompt: &Prompt) -> Result<String, Error> {
        if let Some(Message::System(text)) = prompt.messages.first() {
            self.systems.borrow_mut().push(text.clone());
        }
        self.reasonings.borrow_mut().push(prompt.reasoning);
        self.thinking
            .borrow_mut()
            .push(prompt.messages.iter().any(|m| {
                matches!(
                    m,
                    Message::Assistant {
                        thinking: Some(_),
                        ..
                    }
                )
            }));
        let users: Vec<&str> = prompt
            .messages
            .iter()
            .filter_map(|m| match m {
                Message::User(text) | Message::Tool { content: text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        self.users.borrow_mut().push(users.join("\n"));
        self.orders.borrow_mut().push(
            prompt
                .messages
                .iter()
                .map(|m| match m {
                    Message::System(_) => "system",
                    Message::User(_) => "user",
                    Message::Runtime(_) => "runtime",
                    Message::Wake(_) => "wake",
                    Message::Assistant { .. } => "assistant",
                    Message::Tool { .. } => "tool",
                })
                .collect(),
        );
        self.runtimes.borrow_mut().push(
            prompt
                .messages
                .iter()
                .filter_map(|m| match m {
                    Message::Runtime(text) => Some(text.clone()),
                    _ => None,
                })
                .collect(),
        );
        let instruction = prompt.instruction.unwrap_or("-");
        Ok(format!(
            "[{} messages; {instruction}]<think>\n",
            prompt.messages.len()
        ))
    }

    fn generate(
        &self,
        request: &Request,
        on_thinking: &mut dyn FnMut(&str),
        on_text: &mut dyn FnMut(&str),
    ) -> Result<Generated, Error> {
        self.prompts.borrow_mut().push(request.prompt.to_owned());
        if let Some(prompt) = request.structured {
            self.structured.borrow_mut().push(
                prompt
                    .messages
                    .iter()
                    .filter_map(|m| match m {
                        Message::Runtime(text) => Some(text.clone()),
                        _ => None,
                    })
                    .collect(),
            );
        }
        self.uploads.borrow_mut().push(request.media.to_vec());
        let generated = self
            .outputs
            .borrow_mut()
            .pop_front()
            .expect("a scripted output");
        // A scripted request that the server does not answer.
        if generated.text == "!unreachable" {
            return Err(crate::backend::error::Error::ServerUnreachable {
                kind: agentlibre_common::settings::ServerKind::Llama,
                url: "http://127.0.0.1:18080".into(),
                detail: "connection refused".into(),
            }
            .into());
        }
        if let Some(thinking) = &generated.thinking {
            for piece in thinking.split_inclusive(' ') {
                on_thinking(piece);
            }
        }
        for piece in generated.text.split_inclusive(' ') {
            on_text(piece);
        }
        Ok(generated)
    }

    fn count_tokens(&self, text: &str) -> Result<usize, Error> {
        if self.generated.iter().any(|generated| generated == text) {
            // A generation counts as its characters (AGL-012).
            return Ok(text.chars().count());
        }
        Ok(self.counts.borrow_mut().pop_front().unwrap_or(self.tokens))
    }

    fn context_size(&self) -> Result<usize, Error> {
        Ok(16384)
    }

    fn media_marker(&self) -> Result<String, Error> {
        self.marker.clone().ok_or(crate::error::Error::from(crate::backend::error::Error::NoMultimodal))
    }

    fn hears_audio(&self) -> Result<bool, Error> {
        Ok(self.hears)
    }

    fn health(&self) -> Option<u16> {
        None
    }

    fn url(&self) -> &str {
        "http://127.0.0.1:0"
    }
}

#[derive(Default)]
/// The lines of the report, the prompt sizes it was told (D152) and the
/// tokens each generation decoded (AGL-012).
struct Log(Vec<String>, Vec<usize>, Vec<usize>);

impl Sink for Log {
    fn send(&mut self, report: Report) {
        match report {
            Report::Event(Event::State(state)) => self.state(&state),
            Report::Thinking(piece) => self.thinking(&piece),
            Report::ActionText(piece) => self.action_text(&piece),
            Report::Event(Event::Call { text, call }) => {
                if let Some(text) = text {
                    self.text(&text);
                }
                self.call(&call);
            }
            Report::Event(Event::Result { outcome, .. }) => self.result(outcome),
            Report::Event(Event::Answer(text)) => self.answer(&text),
            Report::Event(Event::Memory { name, kind, text }) => {
                self.memory(&name, kind, text.as_deref())
            }
            Report::Event(Event::CutOff(_)) => self.cut_off(),
            Report::Stirred {
                attempt,
                max,
                error,
            } => self.stirred(attempt, max, &error),
            Report::Compacting => self.compacting(),
            Report::Compacted => self.compacted(),
            Report::ContextUsed(tokens) => self.context_used(tokens),
            Report::Decoded(tokens) => self.decoded(tokens),
            _ => {}
        }
    }
}

impl Log {
    fn state(&mut self, state: &str) {
        self.0.push(format!("[{state}]"));
    }
    fn thinking(&mut self, piece: &str) {
        match self.0.last_mut() {
            Some(last) if last.starts_with("thinking: ") => last.push_str(piece),
            _ => self.0.push(format!("thinking: {piece}")),
        }
    }
    fn action_text(&mut self, piece: &str) {
        match self.0.last_mut() {
            Some(last) if last.starts_with("stream: ") => last.push_str(piece),
            _ => self.0.push(format!("stream: {piece}")),
        }
    }
    fn text(&mut self, text: &str) {
        self.0.push(format!("text: {text}"));
    }
    fn answer(&mut self, text: &str) {
        self.0.push(format!("answer: {text}"));
    }
    fn call(&mut self, call: &ToolCall) {
        self.0.push(format!("> {}", call.name));
    }
    fn result(&mut self, outcome: Outcome) {
        self.0.push(format!("  {}", outcome.name()));
    }
    fn compacting(&mut self) {
        self.0.push("compacting".into());
    }
    fn compacted(&mut self) {
        self.0.push("[compacted]".into());
    }
    fn memory(&mut self, name: &str, kind: agentlibre_forge::memory::Kind, text: Option<&str>) {
        self.0.push(format!("memory {}{name} {}", kind.sign(), text.unwrap_or("-")));
    }
    fn cut_off(&mut self) {
        self.0.push("[cut off]".into());
    }
    fn stirred(&mut self, attempt: u32, max: u32, error: &str) {
        self.0.push(format!("[stir {attempt}/{max}: {error}]"));
    }
    fn context_used(&mut self, tokens: usize) {
        self.1.push(tokens);
    }
    fn decoded(&mut self, tokens: usize) {
        self.2.push(tokens);
    }
}

fn bash_call(command: &str) -> String {
    format!(
        "<tool_call>\n<function=bash>\n<parameter=command>\n{command}\n</parameter>\n</function>\n</tool_call>"
    )
}

const THOUGHT: Stop = Stop::End;

fn run(
    function: &Function,
    script: &Script,
    dir: &TempDir,
    message: &str,
) -> (Result<TurnEnd, Error>, Vec<String>, Session) {
    run_level(function, script, dir, message, None)
}

fn run_level(
    function: &Function,
    script: &Script,
    dir: &TempDir,
    message: &str,
    reasoning: Option<ReasoningLevel>,
) -> (Result<TurnEnd, Error>, Vec<String>, Session) {
    run_stirred(function, script, dir, message, reasoning, false)
}

/// A turn in the stirred mode (AGL-030): the action phase is unconstrained
/// and a parse failure is a corrective retry.
fn run_stirred(
    function: &Function,
    script: &Script,
    dir: &TempDir,
    message: &str,
    reasoning: Option<ReasoningLevel>,
    stirred: bool,
) -> (Result<TurnEnd, Error>, Vec<String>, Session) {
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    let end = agent_stirred(function, script, &mut session, dir, reasoning, stirred)
        .turn(message, &mut log);
    (end, log.0, session)
}

fn agent<'a>(
    function: &'a Function,
    script: &'a Script,
    session: &'a mut Session,
    dir: &'a TempDir,
    reasoning: Option<ReasoningLevel>,
) -> Agent<'a> {
    agent_stirred(function, script, session, dir, reasoning, false)
}

fn agent_stirred<'a>(
    function: &'a Function,
    script: &'a Script,
    session: &'a mut Session,
    dir: &'a TempDir,
    reasoning: Option<ReasoningLevel>,
    stirred: bool,
) -> Agent<'a> {
    agent_searching(function, script, session, dir, reasoning, &crate::search::NoSearch, stirred)
}

fn agent_searching<'a>(
    function: &'a Function,
    script: &'a Script,
    session: &'a mut Session,
    dir: &'a TempDir,
    reasoning: Option<ReasoningLevel>,
    search: &'a dyn crate::search::Searcher,
    stirred: bool,
) -> Agent<'a> {
    script.stirred.set(stirred);
    Agent {
        function,
        function_name: "f",
        backend: script,
        session,
        workspace: &dir.0,
        context: 16384,
        forge: ForgeEnv {
            lang: agentlibre_common::i18n::Lang::En,
            auto_rehome: true,
            data: &dir.0,
            plane: None,
        },
        forge_description: crate::tools::spec::FORGE.to_owned(),
        reasoning,
        image_tokens: 1000,
        whisper: &NoWhisper,
        search,
        memory: &NoMemory,
        // No skills for the agents of tests; a test that needs them makes
        // its own (AGL-152).
        skills: &*Box::leak(Box::new(crate::skills::Skills::default())),
        about: None,
        flows: None,
        feed: None,
    }
}

/// A workspace with no memory store.
struct NoMemory;

impl agentlibre_forge::memory::Home for NoMemory {
    fn read(&self) -> Option<PathBuf> {
        None
    }
    fn write(&self) -> Result<(PathBuf, Vec<String>), agentlibre_forge::Error> {
        Err(agentlibre_common::error::Error::Read {
            path: "no store".into(),
            source: std::io::Error::other("no store"),
        }
        .into())
    }
}

/// A memory directory of the test: read when it exists, made on a write.
struct DirMemory(PathBuf);

impl agentlibre_forge::memory::Home for DirMemory {
    fn read(&self) -> Option<PathBuf> {
        self.0.is_dir().then(|| self.0.clone())
    }
    fn write(&self) -> Result<(PathBuf, Vec<String>), agentlibre_forge::Error> {
        fs::create_dir_all(&self.0).unwrap();
        Ok((self.0.clone(), vec!["the store was made".into()]))
    }
}

/// A searcher that records what it is asked and answers with `reply`.
struct FakeSearch {
    asked: std::cell::RefCell<Vec<crate::search::Request>>,
    reply: ToolResult,
}

impl FakeSearch {
    fn new(outcome: Outcome, content: &str) -> FakeSearch {
        FakeSearch {
            asked: Default::default(),
            reply: ToolResult {
                outcome,
                content: content.into(),
            },
        }
    }
}

impl crate::search::Searcher for FakeSearch {
    fn search(&self, request: &crate::search::Request) -> ToolResult {
        self.asked.borrow_mut().push(crate::search::Request {
            query: request.query.clone(),
            source: request.source.clone(),
            language: request.language.clone(),
            limit: request.limit,
        });
        ToolResult {
            outcome: self.reply.outcome,
            content: self.reply.content.clone(),
        }
    }
}

fn search_call(args: &[(&str, &str)]) -> String {
    let params: String = args
        .iter()
        .map(|(name, value)| format!("<parameter={name}>\n{value}\n</parameter>\n"))
        .collect();
    format!("<tool_call>\n<function=search>\n{params}</function>\n</tool_call>")
}

/// The results of the events, with their outcomes.
fn results(session: &Session) -> Vec<(Outcome, String)> {
    session
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Result { outcome, content, .. } => Some((*outcome, content.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn search_runs_in_the_agent_and_its_text_is_the_result() {
    let dir = TempDir::new();
    let script = Script::new(&[
        ("Look it up.", THOUGHT),
        (&search_call(&[("language", "uk"), ("limit", "3"), ("query", "Київ"), ("source", "wikipedia")]), Stop::End),
        ("Done.", THOUGHT),
        ("It is a city.", Stop::End),
    ]);
    let search = FakeSearch::new(Outcome::Ok, "1. Київ\n   https://x.example/");
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let end = agent_searching(&minimal, &script, &mut session, &dir, None, &search, false)
        .turn("what is Kyiv", &mut Log::default());
    assert!(matches!(end, Ok(TurnEnd::Answer(_))), "{end:?}");
    assert_eq!(
        *search.asked.borrow(),
        vec![crate::search::Request {
            query: "Київ".into(),
            source: "wikipedia".into(),
            language: "uk".into(),
            limit: 3,
        }]
    );
    assert_eq!(
        results(&session),
        vec![(Outcome::Ok, "1. Київ\n   https://x.example/".to_owned())]
    );
}

#[test]
fn a_failed_search_is_a_result_the_model_reads_not_a_stop() {
    let dir = TempDir::new();
    let script = Script::new(&[
        ("Try.", THOUGHT),
        (&search_call(&[("query", "rust"), ("source", "web")]), Stop::End),
        ("Hm.", THOUGHT),
        // Longer than 512 characters: the check of the arguments refuses it.
        (&search_call(&[("query", &"a".repeat(513)), ("source", "web")]), Stop::End),
        ("Hm.", THOUGHT),
        ("I could not search.", Stop::End),
    ]);
    let search = FakeSearch::new(Outcome::Fail, "The search service is rate limited; try again later.");
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let end = agent_searching(&minimal, &script, &mut session, &dir, None, &search, false)
        .turn("search", &mut Log::default());
    assert!(matches!(end, Ok(TurnEnd::Answer(_))), "{end:?}");
    let results = results(&session);
    assert_eq!(results[0], (Outcome::Fail, "The search service is rate limited; try again later.".to_owned()));
    assert_eq!(results[1].0, Outcome::Fail);
    assert!(results[1].1.contains("512"), "{}", results[1].1);
    // The service was asked once: the second call never reached it.
    assert_eq!(search.asked.borrow().len(), 1);
}

#[test]
fn without_search_the_tool_is_not_in_the_list_nor_the_grammar() {
    let mut minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let names = |function: &Function| -> Vec<&'static str> {
        function_tools(function, "").iter().map(|doc| doc.name).collect()
    };
    assert!(names(&minimal).contains(&"search"));
    minimal.without_tool("search");
    assert!(!names(&minimal).contains(&"search"));
    assert!(names(&minimal).contains(&"bash"));
    let state = &minimal.states[minimal.initial];
    let (grammar, root) = action::grammar(&minimal.format, &state.actions);
    let text = grammar.render(&root);
    assert!(!text.contains("search"), "{text}");
    assert!(text.contains("bash"));
}

/// Whisper that is not there.
struct NoWhisper;

impl crate::attach::Transcriber for NoWhisper {
    fn transcribe(&self, _: &agentlibre_common::media::Source, _: &mut dyn FnMut(&str)) -> Result<String, Error> {
        Err(crate::engine::error::Error::EngineNotFound { engine: "whisper-server".into() }.into())
    }
    fn hear(&self, _: &[u8], _: Option<&str>) -> Result<crate::whisper::Heard, Error> {
        Err(crate::engine::error::Error::EngineNotFound { engine: "whisper-server".into() }.into())
    }
}

fn kinds(session: &Session) -> Vec<&'static str> {
    session
        .events
        .iter()
        .map(|e| match e {
            Event::User(_) => "user",
            Event::Wake { .. } => "wake",
            Event::State(_) => "state",
            Event::Thinking(_) => "thinking",
            Event::Call { .. } => "call",
            Event::Result { .. } => "result",
            Event::Forge { .. } => "forge",
            Event::Answer(_) => "answer",
            Event::Stop(_) => "stop",
            Event::End(_) => "end",
            Event::Compact { .. } => "compact",
            Event::CutOff(_) => "cut_off",
            Event::Media(_) => "media",
            Event::Memory { .. } => "memory",
            Event::Stir { .. } => "stir",
            Event::Command(_) => "command",
            Event::System { .. } => "system",
        })
        .collect()
}

#[test]
fn a_failed_action_request_after_a_thinking_keeps_the_thinking_and_the_grammar() {
    // AGL-121, D21, D50: the agent writes the step's log, also when the
    // action's request fails; the file is what it was when the backend
    // wrote it.
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[("I will list files", THOUGHT), ("!unreachable", Stop::End)]);
    let (end, _, session) = run(&minimal, &script, &dir, "Say hello");
    assert!(matches!(end, Err(crate::error::Error::Backend(crate::backend::error::Error::ServerUnreachable { .. }))), "{end:?}");
    assert_eq!(kinds(&session), ["user", "state", "thinking", "stop"]);
    let file = fs::read_to_string(session.file_path()).unwrap();
    let thinking = file.find("I will list files").unwrap();
    let grammar = file.find("\"kind\":\"grammar\"").expect("the grammar's line");
    let stop = file.rfind("server_error").expect("the stop's line");
    assert!(thinking < grammar && grammar < stop, "{file}");
}

#[test]
fn a_servers_failure_tells_the_wire_a_stop_not_a_failure() {
    // AGL-135, D1: what the surfaces are told is `Stop(server_error)`, not
    // `Failed`: that is what draws the critical card with Continue (AGL-074,
    // D10) when the model's server dies.
    #[derive(Default)]
    struct Wire(Vec<String>);

    impl Sink for Wire {
        fn send(&mut self, report: Report) {
            if let Report::Transition(transition) = report {
                self.0.push(transition.event.name());
            }
        }
    }

    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[("!unreachable", Stop::End)]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut wire = Wire::default();
    let mut observer = Observer::new();
    observer.attach(&session);
    let end = agent(&minimal, &script, &mut session, &dir, None)
        .turn_observed("Say hello", None, &mut wire, &mut observer);
    assert!(matches!(end, Err(crate::error::Error::Backend(crate::backend::error::Error::ServerUnreachable { .. }))), "{end:?}");
    assert_eq!(wire.0.last().map(String::as_str), Some("stop_server_error"));
}

#[test]
fn a_call_then_an_answer() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("I will list files", THOUGHT),
        (&bash_call("echo hello"), Stop::End),
        ("Done.", THOUGHT),
        ("It printed hello.", Stop::End),
    ]);
    let (end, log, session) = run(&minimal, &script, &dir, "Say hello");
    assert_eq!(end.unwrap(), TurnEnd::Answer("It printed hello.".into()));
    assert_eq!(
        log,
        [
            "[inference]",
            "thinking: I will list files",
            "> bash",
            "  ok",
            "thinking: Done.",
            "stream: It printed hello.",
            "answer: It printed hello."
        ]
    );
    assert_eq!(
        kinds(&session),
        [
            "user", "state", "thinking", "call", "result", "thinking", "answer"
        ]
    );
    assert!(matches!(&session.events[4], Event::Result { content, .. } if content == "hello\n"));
    let prompts = script.prompts.borrow();
    // The thinking is closed before the action, and the second step sees
    // the first one in its history.
    assert_eq!(
        prompts[1],
        "[2 messages; -]<think>\nI will list files\n</think>\n\n"
    );
    assert!(prompts[2].starts_with("[4 messages; -]"));
}

#[test]
fn the_off_level_silences_the_thinking() {
    let function = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    // A level keeps the thinking: two generations.
    let dir = TempDir::new();
    let script = Script::new(&[("I will answer", THOUGHT), ("Answer.", Stop::End)]);
    let (end, log, session) = run_level(&function, &script, &dir, "hi", Some(ReasoningLevel::Low));
    assert_eq!(end.unwrap(), TurnEnd::Answer("Answer.".into()));
    assert!(log.iter().any(|line| line.starts_with("thinking: ")));
    assert_eq!(kinds(&session), ["user", "state", "thinking", "answer"]);
    // `Off` silences it: the one action generation, no thinking.
    let dir = TempDir::new();
    let script = Script::new(&[("Answer.", Stop::End)]);
    let (end, log, session) = run_level(&function, &script, &dir, "hi", Some(ReasoningLevel::Off));
    assert_eq!(end.unwrap(), TurnEnd::Answer("Answer.".into()));
    assert!(!log.iter().any(|line| line.starts_with("thinking: ")));
    assert_eq!(kinds(&session), ["user", "state", "answer"]);
}

#[test]
fn a_step_without_thinking_shows_no_reasoning_in_the_open() {
    let function = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-gemma").unwrap();
    let call = "<|tool_call>call:bash{command:<|\"|>true<|\"|>}<tool_call|>";
    let dir = TempDir::new();
    let script = Script::new(&[
        (&format!("The user wants it run.<channel|>{call}"), Stop::End),
        ("<|channel>thought\n<channel|>Done.", Stop::End),
    ]);
    let (end, log, _) = run_level(&function, &script, &dir, "go", Some(ReasoningLevel::Off));
    assert_eq!(end.unwrap(), TurnEnd::Answer("Done.".into()));
    let streamed: Vec<_> = log.iter().filter(|line| line.starts_with("stream: ")).collect();
    assert_eq!(streamed, ["stream: Done."]);
    assert!(!log.iter().any(|line| line.contains("<channel|>") || line.contains("wants it run")), "{log:?}");
}

#[test]
fn a_state_without_thinking_is_rendered_at_the_off_level() {
    // The llama mode renders a state that does not think with `Off`,
    // whatever the run's level, as the stirred mode does (AGL-043 F16).
    let quiet = function(
        r#"{ system = "s"; initial = "a";
             state.a = { tools.bash = { }; think = false; answer = true; next.otherwise = "a"; }; }"#,
    )
    .unwrap();
    let dir = TempDir::new();
    let script = Script::new(&[("Answer.", Stop::End)]);
    let (end, _, _) = run_level(&quiet, &script, &dir, "hi", Some(ReasoningLevel::Low));
    assert_eq!(end.unwrap(), TurnEnd::Answer("Answer.".into()));
    assert_eq!(*script.reasonings.borrow(), [Some(ReasoningLevel::Off)]);
    // A thinking state keeps the run's level.
    let thinking = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let dir = TempDir::new();
    let script = Script::new(&[("I will answer", THOUGHT), ("Answer.", Stop::End)]);
    run_level(&thinking, &script, &dir, "hi", Some(ReasoningLevel::Low)).0.unwrap();
    assert_eq!(script.reasonings.borrow()[0], Some(ReasoningLevel::Low));
}

#[test]
fn every_generation_reports_its_decoded_tokens() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let outputs: [(&str, Stop); 4] = [
        ("I will list files", THOUGHT),
        (&bash_call("echo hello"), Stop::End),
        ("Done.", THOUGHT),
        ("It printed hello.", Stop::End),
    ];
    let script = Script::new(&outputs);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    agent(&minimal, &script, &mut session, &dir, None)
        .turn("Say hello", &mut log)
        .unwrap();
    // A generation counts as its characters, in the order decoded.
    assert_eq!(
        log.2,
        outputs
            .iter()
            .map(|(text, _)| text.chars().count())
            .collect::<Vec<_>>()
    );
}

#[test]
fn states_and_instructions() {
    let dir = TempDir::new();
    // Three steps: the edit, the failed test and the discarded action.
    let coder = function(&CODER.replace("max_steps_total = 50;", "max_steps_total = 3;")).unwrap();
    fs::write(dir.0.join("lib.rs"), "fn a() {}\n").unwrap();
    let edit = "<tool_call>\n<function=edit>\n<parameter=path>\nlib.rs\n</parameter>\n\
                <parameter=old>\nfn a\n</parameter>\n<parameter=new>\npub fn a\n</parameter>\n\
                </function>\n</tool_call>";
    let script = Script::new(&[
        ("t", THOUGHT),
        (edit, Stop::End),
        // verify does not think.
        (&bash_call("cargo test"), Stop::End),
        ("t", THOUGHT),
        // explore may not answer, so the model goes on until cut off.
        ("<tool_call>\n<function=bash>", Stop::Limit),
    ]);
    let (end, log, _) = run(&coder, &script, &dir, "Make a public");
    assert_eq!(end.unwrap(), TurnEnd::Stopped(StopReason::StepLimit));
    assert_eq!(
        log,
        [
            "[explore]",
            "thinking: t",
            "> edit",
            "  ok",
            "[verify]",
            "> bash",
            "  fail",
            "[explore]",
            "thinking: t",
            "[cut off]"
        ]
    );
    assert_eq!(
        fs::read_to_string(dir.0.join("lib.rs")).unwrap(),
        "pub fn a() {}\n"
    );
    let prompts = script.prompts.borrow();
    assert!(prompts[2].contains("Only verification is available now"));
    assert!(prompts[2].ends_with("<think>\n\n</think>\n\n"));
}

#[test]
fn a_cut_off_action_is_discarded_and_the_model_is_told() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (
            "<tool_call>\n<function=bash>\n<parameter=command>\ncat <<EOF",
            Stop::Limit,
        ),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ]);
    let (end, log, session) = run(&minimal, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Answer("Done.".into()));
    assert_eq!(
        kinds(&session),
        ["user", "state", "thinking", "cut_off", "thinking", "answer"]
    );
    // The discarded tokens (the test counts a generation's characters) and
    // where they were heading (AGL-043 F8).
    let discarded = "<tool_call>\n<function=bash>\n<parameter=command>\ncat <<EOF".chars().count();
    assert_eq!(
        session.events[3],
        Event::CutOff(CutOff {
            // An eighth of the test's 16384 context (AGL-043 F14).
            limit: 2048,
            thinking: None,
            discarded: discarded as u32,
            call: true,
        })
    );
    assert!(log.contains(&"[cut off]".to_string()));
    // The discarded text is not kept; the model reads the notice instead.
    let history = session.history();
    assert_eq!(history.len(), 3);
    assert_eq!(
        history[1],
        Message::Runtime(
            "Your last action hit max_action_tokens (2048) and was discarded; nothing was \
             executed or shown. Split the work into smaller actions, for example write a \
             large file in parts."
                .into()
        )
    );
    // The turn went on with the notice in the second step's prompt.
    assert!(script.prompts.borrow()[2].starts_with("[3 messages"));
}

#[test]
fn stops() {
    let dir = TempDir::new();
    let one_step = function(
        r#"{ system = "s"; max_steps_total = 1; initial = "a";
             state.a = { tools.bash = { }; think = false; answer = true; next.otherwise = "a"; }; }"#,
    )
    .unwrap();
    let script = Script::new(&[(&bash_call("true"), Stop::End)]);
    let (end, _, session) = run(&one_step, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Stopped(StopReason::StepLimit));
    assert_eq!(
        session.events.last(),
        Some(&Event::Stop(StopReason::StepLimit))
    );

    let script = Script::new(&[(
        "<tool_call>\n<function=bash>\n<parameter=command>\nyes",
        Stop::Limit,
    )]);
    // A discarded action is a step (D154).
    let (end, _, session) = run(&one_step, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Stopped(StopReason::StepLimit));
    assert_eq!(
        session.events[session.events.len() - 2..],
        [
            Event::CutOff(CutOff {
                limit: 2048,
                thinking: None,
                discarded: "<tool_call>\n<function=bash>\n<parameter=command>\nyes"
                    .chars()
                    .count() as u32,
                call: true,
            }),
            Event::Stop(StopReason::StepLimit)
        ]
    );

    let mut full = Script::new(&[]);
    full.tokens = 16384;
    let (end, _, _) = run(&one_step, &full, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Stopped(StopReason::ContextFull));

    let script = Script::new(&[("<tool_call>\n<function=nope>", Stop::End)]);
    let (end, _, session) = run(&one_step, &script, &dir, "go");
    assert!(matches!(end, Err(Error::Backend(crate::backend::error::Error::OutsideGrammar(_)))));
    assert_eq!(
        session.events.last(),
        Some(&Event::Stop(StopReason::ServerError))
    );
}

/// A structured generation (AGL-030, D9): the thinking and the text the
/// server split, the calls it structured and the exact usage.
fn structured_step(
    thinking: Option<&str>,
    text: &str,
    calls: &[(&str, &str)],
    stop: Stop,
) -> Generated {
    Generated {
        text: text.into(),
        stop,
        thinking: thinking.map(str::to_owned),
        tool_calls: calls
            .iter()
            .map(|(name, arguments)| StructuredCall {
                name: (*name).into(),
                arguments: (*arguments).into(),
            })
            .collect(),
        prompt_tokens: Some(312),
        completion_tokens: Some(20),
        prefill: None,
    }
}

/// A one-state Function with `policy` and `model` attributes added; the
/// stirs are the model's (AGL-039, D2).
fn stirred_function(policy: &str, model: &str) -> Function {
    function_on(
        &format!(
            r#"{{ system = "s"; initial = "a"; {policy}
                 state.a = {{ tools.bash = {{ }}; think = false; answer = true; next.otherwise = "a"; }}; }}"#
        ),
        &format!(r#"{{ format = agl.formats."qwen3.8"; weights = "m.gguf"; {model} }}"#),
    )
    .unwrap()
}

/// The stirred mode runs a step as one structured generation (AGL-030,
/// D9, D10): a call of the state's tool runs, an answer ends the turn,
/// the thinking the server split is recorded and streamed, and the exact
/// usage is what the report is told (D11).
#[test]
fn stirred_runs_a_structured_call_and_answers() {
    let dir = TempDir::new();
    let thinking = function(
        r#"{ system = "s"; initial = "a"; state.a = { tools.bash = { }; answer = true; next.otherwise = "a"; }; }"#,
    )
    .unwrap();
    let script = Script::structured(vec![
        structured_step(
            Some("Run it."),
            "Looking.",
            &[("bash", "{\"command\":\"echo hi\"}")],
            Stop::End,
        ),
        structured_step(None, "done", &[], Stop::End),
    ]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    let end = agent_stirred(&thinking, &script, &mut session, &dir, None, true)
        .turn("go", &mut log)
        .unwrap();
    assert_eq!(end, TurnEnd::Answer("done".into()));
    assert!(log.0.contains(&"thinking: Run it.".to_string()), "{:?}", log.0);
    assert!(log.0.contains(&"> bash".to_string()));
    assert!(log.0.contains(&"  ok".to_string()));
    // The estimate before each generation (the context check), then the
    // exact count of the usage.
    assert_eq!(log.1, vec![100, 312, 100, 312]);
    assert_eq!(log.2, vec![20, 20]);
    assert!(session
        .events
        .iter()
        .any(|event| matches!(event, Event::Thinking(text) if text == "Run it.")));
    assert!(session.events.iter().any(|event| matches!(
        event,
        Event::Call { text: Some(text), call } if text == "Looking." && call.name == "bash"
    )));
    // Both generations were structured, the step's own prompt only.
    assert_eq!(script.structured.borrow().len(), 2);
}

/// A malformed structured output in the stirred mode: the step is stirred
/// a bounded number of times — an unknown tool, a missing parameter, a
/// bad value — and the turn completes when it lands (AGL-030, D4, D10).
#[test]
fn stirred_retries_a_malformed_call() {
    let dir = TempDir::new();
    let stirred = stirred_function("", "");
    let script = Script::structured(vec![
        structured_step(None, "", &[("nope", "{}")], Stop::End),
        structured_step(None, "", &[("bash", "{}")], Stop::End),
        structured_step(None, "done", &[], Stop::End),
    ]);
    let (end, lines, session) = run_stirred(&stirred, &script, &dir, "go", None, true);
    assert_eq!(end.unwrap(), TurnEnd::Answer("done".into()));
    // Each stir is reported with its number of the most (AGL-043 F8).
    assert!(lines.contains(&"[stir 1/2: `nope` is not a tool of this state]".to_string()), "{lines:?}");
    assert!(lines.contains(&"[stir 2/2: `bash` needs the parameter `command`]".to_string()));
    let errors: Vec<&str> = session
        .events
        .iter()
        .filter_map(|event| match event {
            Event::Stir { error, .. } => Some(error.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        errors,
        [
            "`nope` is not a tool of this state",
            "`bash` needs the parameter `command`"
        ]
    );
    // The nudge rides in as a runtime message of the retry, and it names
    // the state and what was wrong; the first attempt has none.
    let runtimes = script.structured.borrow();
    assert!(runtimes[0].is_empty());
    assert_eq!(runtimes[1].len(), 1);
    assert!(runtimes[1][0].contains("`a` state"));
    assert!(runtimes[1][0].contains("`nope` is not a tool of this state"));
    assert_eq!(runtimes[2].len(), 2);
}

/// A model that never lands in the stirred mode: after `max_stirs` the
/// turn stops with `StirLimit`, no more stirs (AGL-030, D4, D5).
#[test]
fn stirred_stops_at_the_limit() {
    let dir = TempDir::new();
    let stirred = stirred_function("", "max_stirs = 2;");
    let bad = || structured_step(None, "", &[("nope", "{}")], Stop::End);
    let script = Script::structured(vec![bad(), bad(), bad()]);
    let (end, _, session) = run_stirred(&stirred, &script, &dir, "go", None, true);
    assert_eq!(end.unwrap(), TurnEnd::Stopped(StopReason::StirLimit));
    let stirs = session
        .events
        .iter()
        .filter(|event| matches!(event, Event::Stir { .. }))
        .count();
    assert_eq!(stirs, 2);
    assert_eq!(
        session.events.last(),
        Some(&Event::Stop(StopReason::StirLimit))
    );
}

/// A step that hits its budget in the stirred mode — also in the middle of
/// a call's arguments — is a cut-off, not a stir (AGL-030, D10, D154).
#[test]
fn stirred_cut_off_is_not_a_stir() {
    let dir = TempDir::new();
    let stirred = stirred_function("max_steps_total = 1;", "");
    let script = Script::structured(vec![structured_step(
        None,
        "",
        &[("bash", "{\"comm")],
        Stop::Limit,
    )]);
    let (end, lines, session) = run_stirred(&stirred, &script, &dir, "go", None, true);
    assert_eq!(end.unwrap(), TurnEnd::Stopped(StopReason::StepLimit));
    assert!(lines.contains(&"[cut off]".to_string()), "{lines:?}");
    assert!(!session
        .events
        .iter()
        .any(|event| matches!(event, Event::Stir { .. })));
    // A state without thinking: the budget is the action's, and the
    // discarded output was heading for a call (AGL-043 F8).
    assert!(session.events.iter().any(|event| matches!(
        event,
        Event::CutOff(CutOff { limit: 2048, thinking: None, call: true, .. })
    )), "{:?}", session.events);

    // A thinking state: the budget is the thinking's and the action's
    // together, and the cut-off says what the thinking took of it.
    let thinking = function_on(
        r#"{ system = "s"; initial = "a"; max_steps_total = 1;
             state.a = { tools.bash = { }; answer = true; next.otherwise = "a"; }; }"#,
        r#"{ format = agl.formats."qwen3.8"; weights = "m.gguf"; }"#,
    )
    .unwrap();
    let dir = TempDir::new();
    let script = Script::structured(vec![structured_step(
        Some("a long thought"),
        "",
        &[("bash", "{\"comm")],
        Stop::Limit,
    )]);
    let (_, _, session) = run_stirred(&thinking, &script, &dir, "go", None, true);
    let limit = thinking.action_tokens(16_384) + thinking.max_think_tokens;
    assert!(session.events.iter().any(|event| matches!(
        event,
        Event::CutOff(CutOff { limit: l, thinking: Some(_), call: true, .. }) if *l == limit
    )), "{:?}", session.events);
}

/// The structured mapping (AGL-030, D10): an answer, a call with its
/// arguments in the tool's order, the types and the allowed values.
#[test]
fn structured_output_maps_to_an_action() {
    let actions = crate::action::Actions {
        tools: crate::action::builtin_tools(),
        answer: true,
    };
    let call = |name: &str, arguments: &str| StructuredCall {
        name: name.into(),
        arguments: arguments.into(),
    };
    let map = |content: &str, calls: &[StructuredCall]| {
        crate::action::from_structured(&actions, content, calls)
    };
    assert_eq!(
        map("  hi \n", &[]).unwrap(),
        Action::Answer("hi".into())
    );
    assert_eq!(
        map("Now.", &[call("bash", "{\"timeout\": 5, \"command\": \"ls\"}")]).unwrap(),
        Action::Call {
            text: Some("Now.".into()),
            tool: "bash".into(),
            args: vec![
                ("command".into(), Value::Text("ls".into())),
                ("timeout".into(), Value::Int(5)),
            ],
        }
    );
    // An integer given as a string parses; the range is checked.
    assert!(matches!(
        map("", &[call("bash", "{\"command\":\"ls\",\"timeout\":\"7\"}")]).unwrap(),
        Action::Call { args, .. } if args[1].1 == Value::Int(7)
    ));
    for (calls, content) in [
        (vec![call("bash", "{\"command\":\"ls\",\"timeout\":9999}")], ""),
        (vec![call("bash", "{\"command\":\"ls\",\"extra\":1}")], ""),
        (vec![call("bash", "{\"command\":")], ""),
        (vec![call("bash", "[1]")], ""),
        (vec![call("bash", "{\"command\":\"ls\",\"timeout\":\"soon\"}")], ""),
        (vec![call("nope", "{}")], ""),
        (vec![], ""),
    ] {
        assert!(map(content, &calls).is_err(), "{calls:?}");
    }
    // A state that takes no answer refuses a text without a call.
    let only_tools = crate::action::Actions {
        answer: false,
        ..actions.clone()
    };
    assert!(crate::action::from_structured(&only_tools, "hi", &[]).is_err());
}

#[test]
fn thinking_at_the_limit_is_closed() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[("a long thought ", Stop::Limit), ("ok", Stop::End)]);
    let (end, _, _) = run(&minimal, &script, &dir, "hi");
    assert_eq!(end.unwrap(), TurnEnd::Answer("ok".into()));
    assert_eq!(
        script.prompts.borrow()[1],
        "[2 messages; -]<think>\na long thought\n</think>\n\n"
    );
}

#[test]
fn only_function_tools_are_listed() {
    let answer_only =
        function(r#"{ system = "s"; initial = "a"; state.a.answer = true; }"#)
            .unwrap();
    assert!(function_tools(&answer_only, "").is_empty());
    let coder = function(CODER).unwrap();
    let names: Vec<&str> = function_tools(&coder, "").iter().map(|d| d.name).collect();
    // The implicit forge (AGL-011) is a tool of the tool states.
    assert_eq!(names, ["bash", "edit", "forge"]);
}

#[test]
fn text_before_a_call_streams_and_is_reported_whole() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("t", THOUGHT),
        (&format!("I will run it.\n{}", bash_call("true")), Stop::End),
        ("t", THOUGHT),
        ("Done.", Stop::End),
    ]);
    let (end, log, _) = run(&minimal, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Answer("Done.".into()));
    assert_eq!(
        log,
        [
            "[inference]",
            "thinking: t",
            "stream: I will run it.\n",
            "text: I will run it.",
            "> bash",
            "  ok",
            "thinking: t",
            "stream: Done.",
            "answer: Done."
        ]
    );
}

/// Token counts of a step that overflows the context (with 4096 for
/// thinking and 2048 for the action) and of a compaction prompt that fits
/// with its 2048 tokens.
const OVERFLOW: usize = 12_000;
const FITS: usize = 5_000;

#[test]
fn a_full_context_is_compacted_and_the_turn_goes_on() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        (" The user said go; true ran. ", Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ])
    .with_counts(&[100, OVERFLOW, FITS]);
    let (end, log, session) = run(&minimal, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Answer("Done.".into()));
    assert_eq!(
        log,
        [
            "[inference]",
            "thinking: t1",
            "> bash",
            "  ok",
            "compacting",
            "[compacted]",
            "thinking: t2",
            "stream: Done.",
            "answer: Done."
        ]
    );
    assert_eq!(
        kinds(&session),
        [
            "user", "state", "thinking", "call", "result", "compact", "thinking", "answer"
        ]
    );
    // The summary keeps the question that started the turn (F31).
    assert_eq!(
        session.events[5],
        Event::Compact {
            summary: "The user said go; true ran.".into(),
            question: Some("go".into()),
        }
    );
    let prompts = script.prompts.borrow();
    // The summary is asked for after the history, without thinking.
    assert!(prompts[2].starts_with("[4 messages; Summarize the conversation so far"));
    assert!(prompts[2].ends_with("<think>\n\n</think>\n\n"));
    // The renders: two steps, the summary, the count of the history after
    // it (AGL-043 F7), a step.
    assert_eq!(*script.thinking.borrow(), [false, true, false, false, false]);
    // The turn goes on from the summary and the kept question (F31).
    assert!(prompts[3].starts_with("[3 messages; -]"));
    // The summary is a runtime message, not the human's (AGL-009), and the
    // kept question follows it (F31).
    assert_eq!(
        session.history()[0],
        Message::Runtime("The user said go; true ran.".into())
    );
    assert_eq!(session.history()[1], Message::User("go".into()));
}

#[test]
fn the_system_message_is_the_functions_system_and_nothing_more() {
    let dir = TempDir::new();
    let agentlibre =
        Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-high").unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        (" The user said go; true ran. ", Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ])
    .with_counts(&[100, OVERFLOW, FITS]);
    let (end, _, _) = run(&agentlibre, &script, &dir, "go");
    assert!(end.is_ok());
    // A step, a step, the compaction, the count after it (AGL-043 F7), a
    // step: all carry the Function's `system`, the same text each time
    // (AGL-017, D4, D8): the persona and the runtime part of `agentLIBRE`,
    // no paragraph about the forge.
    let systems = script.systems.borrow();
    assert_eq!(systems.len(), 5);
    // The action's limit is told at the context, an eighth of the test's
    // 16384 (AGL-043 F14).
    let told = agentlibre.system_at(16_384);
    assert!(systems.iter().all(|system| *system == told));
    assert!(told.contains("Messages that start with [agentLIBRE runtime]"));
    assert!(told.contains("at most 2048 tokens"));
    assert!(!told.contains("forge"));
}

#[test]
fn the_agentlibre_function_sends_the_persona_and_the_runtime_part() {
    let dir = TempDir::new();
    let agentlibre =
        Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-high").unwrap();
    let script = Script::new(&[("t1", THOUGHT), ("Hello.", Stop::End)]);
    let (end, _, _) = run(&agentlibre, &script, &dir, "hi");
    assert!(end.is_ok());
    let systems = script.systems.borrow();
    assert_eq!(systems.len(), 1);
    assert_eq!(systems[0], agentlibre.system_at(16_384));
    assert!(systems[0].starts_with("You are DinoBot"));
    assert!(systems[0].contains("Messages that start with [agentLIBRE runtime]"));
}

#[test]
fn the_minimal_function_sends_the_one_line_system() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[("t1", THOUGHT), ("Hello.", Stop::End)]);
    let (end, _, _) = run(&minimal, &script, &dir, "hi");
    assert!(end.is_ok());
    let systems = script.systems.borrow();
    assert_eq!(systems.len(), 1);
    assert_eq!(
        systems[0],
        "You are an AI agent running on agentLIBRE (agl), an agentic system."
    );
}

#[test]
fn the_prompt_size_of_every_step_is_reported() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        (" The user said go; true ran. ", Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ])
    .with_counts(&[100, OVERFLOW, FITS, 200]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    agent(&minimal, &script, &mut session, &dir, None)
        .turn("go", &mut log)
        .unwrap();
    // The summary prompt (the third count) is not a step; the history
    // after the summary is reported at once (the fourth, AGL-043 F7), then
    // the next step's prompt (the default count).
    assert_eq!(log.1, [100, OVERFLOW, 200, 100]);
}

#[test]
fn a_cut_summary_is_asked_again_shorter_then_kept_with_a_note() {
    // AGL-043 F6: the summary reached its budget (4096 at the test's
    // 16384 context): one more request, shorter; that one fits.
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("a long summary", Stop::Limit),
        ("Shorter.", Stop::End),
        ("t", THOUGHT),
        ("Done.", Stop::End),
    ])
    .with_counts(&[OVERFLOW, FITS, FITS]);
    let (end, _, session) = run(&minimal, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Answer("Done.".into()));
    assert!(session.events.iter().any(|event| matches!(
        event,
        Event::Compact { summary, .. } if summary == "Shorter."
    )));
    let prompts = script.prompts.borrow();
    assert!(!prompts[0].contains("Write it shorter"));
    assert!(prompts[1].contains("Write it shorter: the summary must fit in 4096 tokens."));
    drop(prompts);

    // Cut again: it is kept, and the model is told it is incomplete.
    let script = Script::new(&[
        ("a long summary", Stop::Limit),
        ("Still long", Stop::Limit),
        ("t", THOUGHT),
        ("Done.", Stop::End),
    ])
    .with_counts(&[OVERFLOW, FITS, FITS]);
    let (end, _, session) = run(&minimal, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Answer("Done.".into()));
    assert_eq!(
        session.history()[0],
        Message::Runtime(
            "Still long\n\n(This summary was cut at its limit of 4096 tokens and is incomplete.)"
                .into()
        )
    );
}

#[test]
fn a_context_that_compaction_cannot_free_stops_the_turn() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    // The compaction prompt itself does not fit.
    let script = Script::new(&[]).with_counts(&[OVERFLOW, 15_000]);
    let (end, log, session) = run(&minimal, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Stopped(StopReason::ContextFull));
    assert_eq!(log, ["[inference]", "compacting"]);
    assert_eq!(kinds(&session), ["user", "state", "stop"]);

    // An empty summary is dropped, also when the shorter retry of a cut
    // one is empty (AGL-043 F6).
    for summaries in [&[(" \n", Stop::End)][..], &[("a long summary", Stop::Limit), (" ", Stop::End)]] {
        let script = Script::new(summaries).with_counts(&[OVERFLOW, FITS, FITS]);
        let (end, _, session) = run(&minimal, &script, &dir, "go");
        assert_eq!(end.unwrap(), TurnEnd::Stopped(StopReason::ContextFull));
        assert_eq!(kinds(&session), ["user", "state", "stop"]);
    }

    // Still too long after a summary: nothing is left to compact.
    // The counts: the step, the summary request, the history after the
    // summary (AGL-043 F7), the next step.
    let script =
        Script::new(&[("s", Stop::End)]).with_counts(&[OVERFLOW, FITS, OVERFLOW, OVERFLOW]);
    let (end, _, session) = run(&minimal, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Stopped(StopReason::ContextFull));
    assert_eq!(kinds(&session), ["user", "state", "compact", "stop"]);
}

#[test]
fn a_summary_request_over_the_context_is_cut_to_fit() {
    // AGL-038, D5: the summary request of 15000 tokens does not fit with
    // its 4096; the long tool result is cut to its head and tail, and the
    // second count fits.
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("head -c 5000 /dev/zero | tr '\\0' x"), Stop::End),
        (" A long output. ", Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ])
    // Before the overflow, the two parts of the long output are counted.
    .with_counts(&[100, 10, 10, OVERFLOW, 15_000, FITS]);
    let (end, log, session) = run(&minimal, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Answer("Done.".into()));
    assert!(log.contains(&"[compacted]".to_string()), "{log:?}");
    assert_eq!(
        session.events[5],
        Event::Compact {
            summary: "A long output.".into(),
            question: Some("go".into()),
        }
    );
    let users = script.users.borrow();
    // The first summary request has the result as the model saw it, its
    // end being 80% of an eighth of the context (AGL-049); the second the cut.
    assert!(users[2].contains(&"x".repeat(1600)));
    assert!(users[3].contains("characters cut for the summary]"));
    assert!(!users[3].contains(&"x".repeat(2000)));
}

#[test]
fn a_summary_request_without_results_to_cut_drops_the_oldest_turn() {
    // AGL-038, D5: no tool result to cut — the first turn goes, the latest
    // is kept.
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("t", THOUGHT),
        ("Hi.", Stop::End),
        (" Greeted, then go. ", Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ])
    .with_counts(&[100, OVERFLOW, 15_000, FITS]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    agent(&minimal, &script, &mut session, &dir, None)
        .turn("hello", &mut log)
        .unwrap();
    let end = agent(&minimal, &script, &mut session, &dir, None).turn("go", &mut log);
    assert_eq!(end.unwrap(), TurnEnd::Answer("Done.".into()));
    let users = script.users.borrow();
    assert_eq!(users[2], "hello\ngo");
    assert_eq!(users[3], "go");
    // The latest turn alone that does not fit is still impossible (the
    // test `a_context_that_compaction_cannot_free_stops_the_turn`).
}

#[test]
fn the_early_compaction_keeps_room_for_the_summary() {
    // AGL-038, D6, D9: at a 65536 context the reserve is 18432 (the
    // action's eighth 8192 + 4096 + a tool's output 2048 + the summary's
    // 4096, AGL-043 F6, F14, AGL-049); a history of 50000 compacts early with
    // the setting on, and runs the step with it off.
    let dir = TempDir::new();
    let mut early = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    assert!(!early.compact_early);
    assert_eq!(super::early_reserve(&early, 65_536), 18_432);
    early.compact_early = true;
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        (" Early. ", Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ])
    .with_counts(&[100, 50_000, FITS, 200]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    let mut on = agent(&early, &script, &mut session, &dir, None);
    on.context = 65_536;
    assert_eq!(on.turn("go", &mut log).unwrap(), TurnEnd::Answer("Done.".into()));
    assert_eq!(
        kinds(&session),
        ["user", "state", "thinking", "call", "result", "compact", "thinking", "answer"]
    );
    let late = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ])
    .with_counts(&[100, 50_000]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut off = agent(&late, &script, &mut session, &dir, None);
    off.context = 65_536;
    assert_eq!(off.turn("go", &mut log).unwrap(), TurnEnd::Answer("Done.".into()));
    assert!(!kinds(&session).contains(&"compact"));
}

#[test]
fn compaction_on_request() {
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[("t", THOUGHT), ("Hi.", Stop::End), ("Greeted.", Stop::End)]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    assert_eq!(
        agent(&minimal, &script, &mut session, &dir, None)
            .compact(&mut log)
            .unwrap(),
        Compaction::Nothing
    );
    agent(&minimal, &script, &mut session, &dir, None)
        .turn("hello", &mut log)
        .unwrap();
    let reported = log.1.len();
    assert_eq!(
        agent(&minimal, &script, &mut session, &dir, None)
            .compact(&mut log)
            .unwrap(),
        Compaction::Done
    );
    // The compaction on request reports the context it leaves, with no
    // step after it (AGL-043 F7).
    assert_eq!(log.1.len(), reported + 1);
    assert_eq!(
        session.events.last(),
        Some(&Event::Compact {
            summary: "Greeted.".into(),
            question: None,
        })
    );
    assert_eq!(
        agent(&minimal, &script, &mut session, &dir, None)
            .compact(&mut log)
            .unwrap(),
        Compaction::Nothing
    );
}

fn source(kind: agentlibre_common::media::Kind, bytes: &[u8], ext: &str) -> agentlibre_common::media::Source {
    agentlibre_common::media::Source {
        kind,
        bytes: bytes.to_vec(),
        ext: ext.into(),
        name: format!("f.{ext}"),
    }
}

/// Runs one turn of `message` in `session` against `script`.
fn turn_in(
    session: &mut Session,
    script: &Script,
    dir: &TempDir,
    message: &str,
) -> Result<TurnEnd, Error> {
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    agent(&minimal, script, session, dir, None).turn(message, &mut Log::default())
}

#[test]
fn an_image_becomes_the_marker_and_goes_with_the_request() {
    let dir = TempDir::new();
    let script = Script::new(&[("I see it.", THOUGHT), ("A red square.", Stop::End)]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    session
        .store_media(&source(agentlibre_common::media::Kind::Image, b"IMG", "png"), 1, None)
        .unwrap();
    let end = turn_in(&mut session, &script, &dir, "look at [Image#1] and [Image#9]");
    assert!(matches!(end, Ok(TurnEnd::Answer(_))));
    // The known placeholder is the marker, the unknown one stays text, and
    // the session still has the placeholder (D6).
    assert_eq!(
        script.users.borrow()[0],
        "look at <__media_TEST__> and [Image#9]"
    );
    assert!(matches!(&session.events[1], Event::User(text) if text == "look at [Image#1] and [Image#9]"));
    // Every generation of the step carries the bytes, base64.
    let uploads = script.uploads.borrow();
    assert!(uploads.iter().all(|u| *u == [media::base64(b"IMG")]));
    assert_eq!(uploads.len(), 2);
}

#[test]
fn a_picture_is_counted_by_its_bound() {
    let dir = TempDir::new();
    let script = Script::new(&[("Hm.", THOUGHT), ("Fine.", Stop::End)]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    session
        .store_media(&source(agentlibre_common::media::Kind::Image, b"IMG", "png"), 1, None)
        .unwrap();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let mut log = Log::default();
    agent(&minimal, &script, &mut session, &dir, None)
        .turn("see [Image#1]", &mut log)
        .unwrap();
    // 100 tokens of text, 1000 for the image (`image_tokens`, D10).
    assert_eq!(log.1[0], 1100);
    // Without media the count is the text's.
    let script = Script::new(&[("Hm.", THOUGHT), ("Fine.", Stop::End)]);
    let mut other = Session::create(&dir.0.join("sessions2"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    agent(&minimal, &script, &mut other, &dir, None)
        .turn("no media", &mut log)
        .unwrap();
    assert_eq!(log.1[0], 100);
}

#[test]
fn a_bound_that_does_not_fit_stops_the_turn() {
    let dir = TempDir::new();
    let script = Script::new(&[("Hm.", THOUGHT)]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    for number in 1..=20 {
        session
            .store_media(&source(agentlibre_common::media::Kind::Image, &[number as u8], "png"), number, None)
            .unwrap();
    }
    let all: Vec<String> = (1..=20).map(|n| format!("[Image#{n}]")).collect();
    let end = turn_in(&mut session, &script, &dir, &all.join(" ")).unwrap();
    assert!(matches!(end, TurnEnd::Stopped(StopReason::ContextFull)));
}

#[test]
fn a_video_is_its_frames_each_after_its_time() {
    let dir = TempDir::new();
    let script = Script::new(&[("Hm.", THOUGHT), ("A clip.", Stop::End)]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let media_dir = session.media_dir();
    let first = media::put(&media_dir, b"F0", "jpg").unwrap();
    let second = media::put(&media_dir, b"F1", "jpg").unwrap();
    let clip = media::put(&media_dir, b"CLIP", "mp4").unwrap();
    session
        .append(Event::Media(media::Media {
            kind: agentlibre_common::media::Kind::Video,
            number: 1,
            sha256: clip,
            ext: "mp4".into(),
            name: "c.mp4".into(),
            transcript: None,
            frames: vec![
                media::Frame { at: 0.0, sha256: first },
                media::Frame { at: 61.0, sha256: second },
            ],
        }))
        .unwrap();
    turn_in(&mut session, &script, &dir, "what is in [Video#1]?").unwrap();
    assert_eq!(
        script.users.borrow()[0],
        "what is in [Video#1: frames 0:00 <__media_TEST__> 1:01 <__media_TEST__>]?"
    );
    assert_eq!(
        script.uploads.borrow()[0],
        [media::base64(b"F0"), media::base64(b"F1")]
    );
}

#[test]
fn an_audio_is_its_transcript_or_the_audio_itself_when_the_model_hears() {
    // With a transcript: text, nothing uploaded (D22).
    let dir = TempDir::new();
    let script = Script::new(&[("Hm.", THOUGHT), ("Ok.", Stop::End)]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    session
        .store_media(&source(agentlibre_common::media::Kind::Audio, b"WAV", "wav"), 1, Some("hello there".into()))
        .unwrap();
    turn_in(&mut session, &script, &dir, "[Audio#1]").unwrap();
    assert_eq!(script.users.borrow()[0], "[Audio#1: \"hello there\"]");
    assert!(script.uploads.borrow()[0].is_empty());
    // Without one, and the model hears: the marker and the audio (D19).
    let mut script = Script::new(&[("Hm.", THOUGHT), ("Ok.", Stop::End)]);
    script.hears = true;
    let mut session = Session::create(&dir.0.join("s2"), "f", &dir.0).unwrap();
    session
        .store_media(&source(agentlibre_common::media::Kind::Audio, b"WAV", "wav"), 1, None)
        .unwrap();
    turn_in(&mut session, &script, &dir, "[Audio#1]").unwrap();
    assert_eq!(script.users.borrow()[0], "<__media_TEST__>");
    assert_eq!(script.uploads.borrow()[0], [media::base64(b"WAV")]);
    // Without a transcript and a model that does not hear: said so.
    let script = Script::new(&[("Hm.", THOUGHT), ("Ok.", Stop::End)]);
    let mut session = Session::create(&dir.0.join("s3"), "f", &dir.0).unwrap();
    session
        .store_media(&source(agentlibre_common::media::Kind::Audio, b"WAV", "wav"), 1, None)
        .unwrap();
    turn_in(&mut session, &script, &dir, "[Audio#1]").unwrap();
    assert_eq!(script.users.borrow()[0], "[Audio#1: not transcribed]");
}

#[test]
fn an_image_without_a_projector_is_an_error_that_says_so() {
    let dir = TempDir::new();
    let mut script = Script::new(&[]);
    script.marker = None;
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    session
        .store_media(&source(agentlibre_common::media::Kind::Image, b"IMG", "png"), 1, None)
        .unwrap();
    let end = turn_in(&mut session, &script, &dir, "[Image#1]");
    assert!(matches!(end, Err(Error::Backend(crate::backend::error::Error::NoMultimodal))));
    // A text without media never asks for the marker.
    let mut script = Script::new(&[("Hm.", THOUGHT), ("Ok.", Stop::End)]);
    script.marker = None;
    let mut session = Session::create(&dir.0.join("s2"), "f", &dir.0).unwrap();
    assert!(turn_in(&mut session, &script, &dir, "plain").is_ok());
}

#[test]
fn a_medium_the_server_cannot_take_runs_in_an_earlier_message() {
    // AGL-137, D1: only the newest message, whose medium the server cannot
    // take, fails; a later message runs with that medium as a text.
    let dir = TempDir::new();
    let mut first = Script::new(&[]);
    first.marker = None;
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    session
        .store_media(&source(agentlibre_common::media::Kind::Image, b"IMG", "png"), 1, None)
        .unwrap();
    assert!(matches!(
        turn_in(&mut session, &first, &dir, "[Image#1]"),
        Err(Error::Backend(crate::backend::error::Error::NoMultimodal))
    ));
    // The next message runs; its prompt holds the text in place of [Image#1].
    let mut next = Script::new(&[("Hm.", THOUGHT), ("Ok.", Stop::End)]);
    next.marker = None;
    assert!(turn_in(&mut session, &next, &dir, "plain").is_ok());
    assert!(
        next.users.borrow()[0]
            .contains("[Image#1: the server has no multimodal projector, so it cannot take images]"),
        "{:?}",
        next.users.borrow()
    );
    // D2: a server with a projector again gets the marker for that image.
    let again = Script::new(&[("Hm.", THOUGHT), ("Ok.", Stop::End)]);
    assert!(turn_in(&mut session, &again, &dir, "again").is_ok());
    assert!(again.users.borrow()[0].contains("<__media_TEST__>"));
}

#[test]
fn a_changed_copy_of_a_medium_stops_the_turn_with_its_name() {
    let dir = TempDir::new();
    let script = Script::new(&[]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let kept = session
        .store_media(&source(agentlibre_common::media::Kind::Image, b"IMG", "png"), 1, None)
        .unwrap();
    fs::write(kept.path(&session.media_dir()), b"other").unwrap();
    let end = turn_in(&mut session, &script, &dir, "[Image#1]");
    assert!(matches!(end, Err(Error::Media(crate::media::Error::Changed { .. }))));
}

fn view_call(path: &str) -> String {
    format!(
        "<tool_call>\n<function=view>\n<parameter=path>\n{path}\n</parameter>\n</function>\n</tool_call>"
    )
}

#[test]
fn view_keeps_the_file_and_the_next_step_sees_it() {
    let dir = TempDir::new();
    fs::write(dir.0.join("shot.png"), b"SHOT").unwrap();
    let script = Script::new(&[
        ("Let me look.", THOUGHT),
        (&view_call("shot.png"), Stop::End),
        ("It is a screenshot.", THOUGHT),
        ("A screenshot.", Stop::End),
    ]);
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let (end, log, session) = run(&minimal, &script, &dir, "what is in shot.png?");
    assert!(matches!(end, Ok(TurnEnd::Answer(_))), "{log:?}");
    // The call, the medium, then the result, in the log of the session.
    assert_eq!(
        kinds(&session),
        ["user", "state", "thinking", "call", "media", "result", "thinking", "answer"]
    );
    let Event::Result { content, outcome, .. } = &session.events[5] else {
        panic!("not a result");
    };
    assert_eq!(*outcome, Outcome::Ok);
    assert_eq!(content, "[Image#1] shot.png");
    // The first step had no media; the second has the result as the marker
    // with the picture's bytes.
    let uploads = script.uploads.borrow();
    assert!(uploads[0].is_empty() && uploads[1].is_empty());
    assert_eq!(*uploads.last().unwrap(), [media::base64(b"SHOT")]);
    assert!(script.users.borrow().last().unwrap().contains("<__media_TEST__> shot.png"));
}

#[test]
fn view_of_something_else_is_a_failed_call_the_model_reads() {
    let dir = TempDir::new();
    fs::write(dir.0.join("notes.txt"), b"x").unwrap();
    let script = Script::new(&[
        ("Look.", THOUGHT),
        (&view_call("notes.txt"), Stop::End),
        ("Hm.", THOUGHT),
        (&view_call("missing.png"), Stop::End),
        ("Hm.", THOUGHT),
        ("Cannot.", Stop::End),
    ]);
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let (end, _, session) = run(&minimal, &script, &dir, "see");
    assert!(matches!(end, Ok(TurnEnd::Answer(_))));
    let results: Vec<(Outcome, &str)> = session
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Result { outcome, content, .. } => Some((*outcome, content.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(results[0].0, Outcome::Fail);
    assert!(results[0].1.contains("not an image, a video or an audio"));
    assert_eq!(results[1].0, Outcome::Fail);
    assert!(results[1].1.contains("cannot read"));
    assert!(session.media().is_empty());
}

#[test]
fn view_of_an_image_without_a_projector_fails_before_the_file_is_kept() {
    let dir = TempDir::new();
    fs::write(dir.0.join("shot.png"), b"SHOT").unwrap();
    let mut script = Script::new(&[
        ("Look.", THOUGHT),
        (&view_call("shot.png"), Stop::End),
        ("Hm.", THOUGHT),
        ("No.", Stop::End),
    ]);
    script.marker = None;
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let (_, _, session) = run(&minimal, &script, &dir, "see");
    assert!(session.media().is_empty());
    assert!(matches!(
        session.events.iter().find(|e| matches!(e, Event::Result { .. })),
        Some(Event::Result { outcome: Outcome::Fail, content, .. }) if content.contains("no multimodal projector")
    ));
}

#[test]
fn view_of_an_audio_is_transcribed_when_the_model_does_not_hear() {
    struct Words;
    impl crate::attach::Transcriber for Words {
        fn transcribe(&self, _: &agentlibre_common::media::Source, _: &mut dyn FnMut(&str)) -> Result<String, Error> {
            Ok("good morning".into())
        }
        fn hear(&self, _: &[u8], _: Option<&str>) -> Result<crate::whisper::Heard, Error> {
            unreachable!()
        }
    }
    let dir = TempDir::new();
    fs::write(dir.0.join("v.wav"), b"WAV").unwrap();
    let script = Script::new(&[
        ("Listen.", THOUGHT),
        (&view_call("v.wav"), Stop::End),
        ("Ok.", THOUGHT),
        ("It says good morning.", Stop::End),
    ]);
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut agent = agent(&minimal, &script, &mut session, &dir, None);
    agent.whisper = &Words;
    let end = agent.turn("what is said in v.wav?", &mut Log::default());
    assert!(matches!(end, Ok(TurnEnd::Answer(_))));
    assert_eq!(session.media()[0].transcript.as_deref(), Some("good morning"));
    assert!(script.users.borrow().last().unwrap().contains("[Audio#1: \"good morning\"] v.wav"));
}

fn memory_call(fields: &[(&str, &str)]) -> String {
    let params: String = fields
        .iter()
        .map(|(name, value)| format!("<parameter={name}>\n{value}\n</parameter>\n"))
        .collect();
    format!("<tool_call>\n<function=memory>\n{params}</function>\n</tool_call>")
}

fn turn_with_memory(
    memory: &dyn agentlibre_forge::memory::Home,
    script: &Script,
    dir: &TempDir,
    message: &str,
) -> (Result<TurnEnd, Error>, Log, Session) {
    let default = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    let mut agent = agent(&default, script, &mut session, dir, None);
    agent.memory = memory;
    let end = agent.turn(message, &mut log);
    (end, log, session)
}

#[test]
fn the_memory_index_stands_before_the_history_and_stays_for_the_session() {
    // AGL-047, D1, D2.
    let dir = TempDir::new();
    let memory = dir.0.join("memory");
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("MEMORY.md"), "- [One](one.md) — first\n").unwrap();
    let home = DirMemory(memory.clone());
    let function = Function::load(&[Path::new("/none"), Path::new("/none")],
        "fixture-minimal",
    )
    .unwrap();
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let first = "workspace memory\n- [One](one.md) — first";

    let script = Script::new(&[("t1", THOUGHT), ("Done.", Stop::End)]);
    let mut turn = agent(&function, &script, &mut session, &dir, None);
    turn.memory = &home;
    turn.turn("go", &mut Log::default()).unwrap();
    assert_eq!(script.runtimes.borrow()[0], [first]);
    let order = session.history();
    assert!(matches!(order[0], Message::User(_)));

    // A change of the file does not reach the next turn of the session.
    fs::write(memory.join("MEMORY.md"), "- [Two](two.md) — second\n").unwrap();
    let script = Script::new(&[("t2", THOUGHT), ("Done.", Stop::End)]);
    let mut turn = agent(&function, &script, &mut session, &dir, None);
    turn.memory = &home;
    turn.turn("again", &mut Log::default()).unwrap();
    assert_eq!(script.runtimes.borrow()[0], [first]);

    // A compaction renews it.
    session.renew_memory_index();
    let script = Script::new(&[("t3", THOUGHT), ("Done.", Stop::End)]);
    let mut turn = agent(&function, &script, &mut session, &dir, None);
    turn.memory = &home;
    turn.turn("and again", &mut Log::default()).unwrap();
    assert_eq!(
        script.runtimes.borrow()[0],
        ["workspace memory\n- [Two](two.md) — second"]
    );

    // A session opened again reads it anew.
    let reopened_dir = session.media_dir();
    let id = session.id.clone();
    fs::write(memory.join("MEMORY.md"), "- [Three](three.md) — third\n").unwrap();
    let mut session = Session::open(reopened_dir.parent().unwrap(), &id).unwrap();
    assert_eq!(
        session.memory_index(|| Some("anew".into())),
        Some("anew".to_owned())
    );
    assert_eq!(
        session.memory_index(|| Some("not read".into())),
        Some("anew".to_owned())
    );
}

#[test]
fn the_memory_index_comes_right_after_the_system_prompt() {
    // AGL-047, D1: the next step's history goes after it.
    let dir = TempDir::new();
    let memory = dir.0.join("memory");
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("MEMORY.md"), "- [One](one.md) — first\n").unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ]);
    let (end, _, _) = turn_with_memory(&DirMemory(memory), &script, &dir, "go");
    assert!(end.is_ok());
    let orders = script.orders.borrow();
    assert_eq!(orders[0], ["system", "runtime", "user"]);
    assert_eq!(orders[1], ["system", "runtime", "user", "assistant", "tool"]);
}

#[test]
fn the_memory_index_is_a_runtime_message_each_step_and_not_in_the_history() {
    let dir = TempDir::new();
    let memory = dir.0.join("memory");
    fs::create_dir_all(&memory).unwrap();
    fs::write(
        memory.join("MEMORY.md"),
        "- [Build](build.md) — cargo build\n- [Server](server.md) — 127.0.0.1:18080\n",
    )
    .unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ]);
    let (end, _, session) = turn_with_memory(&DirMemory(memory), &script, &dir, "go");
    assert!(end.is_ok());
    // Every step carries the index as a runtime message, once.
    let runtimes = script.runtimes.borrow();
    assert_eq!(runtimes.len(), 2);
    for step in runtimes.iter() {
        assert_eq!(
            *step,
            ["workspace memory\n- [Build](build.md) — cargo build\n- [Server](server.md) — 127.0.0.1:18080"]
        );
    }
    // It is not stored: the session has no event for it and the history
    // holds no such message (M7, M27).
    assert!(session.history().iter().all(|m| !matches!(m, Message::Runtime(_))));
    // Without a memory store, or with an empty index, there is no message.
    let script = Script::new(&[("t1", THOUGHT), ("Done.", Stop::End)]);
    let (_, _, _) = turn_with_memory(&NoMemory, &script, &dir, "go");
    assert!(script.runtimes.borrow()[0].is_empty());
    let empty = dir.0.join("empty-memory");
    fs::create_dir_all(&empty).unwrap();
    fs::write(empty.join("MEMORY.md"), "\n").unwrap();
    let script = Script::new(&[("t1", THOUGHT), ("Done.", Stop::End)]);
    let (_, _, _) = turn_with_memory(&DirMemory(empty), &script, &dir, "go");
    assert!(script.runtimes.borrow()[0].is_empty());
}

#[test]
fn the_memory_tool_writes_logs_an_event_and_shows_a_marker() {
    let dir = TempDir::new();
    let memory = dir.0.join("memory");
    let script = Script::new(&[
        ("I will note it.", THOUGHT),
        (
            &memory_call(&[
                ("action", "add"),
                ("hook", "how to test"),
                ("text", "Run cargo test."),
                ("title", "Build and test"),
            ]),
            Stop::End,
        ),
        ("Noted.", THOUGHT),
        (
            &memory_call(&[("action", "show"), ("name", "build-and-test")]),
            Stop::End,
        ),
        ("Read.", THOUGHT),
        ("Remembered.", Stop::End),
    ]);
    let (end, log, session) = turn_with_memory(&DirMemory(memory.clone()), &script, &dir, "note the tests");
    assert!(matches!(end, Ok(TurnEnd::Answer(_))), "{:?}", log.0);
    assert_eq!(
        fs::read_to_string(memory.join("build-and-test.md")).unwrap(),
        "# Build and test\n\nRun cargo test.\n"
    );
    assert_eq!(
        fs::read_to_string(memory.join("MEMORY.md")).unwrap(),
        "- [Build and test](build-and-test.md) — how to test\n"
    );
    // The event comes after the call's result; the marker and the text
    // are reported once; a show writes nothing.
    let kinds = kinds(&session);
    assert_eq!(kinds.iter().filter(|k| **k == "memory").count(), 1);
    let call = kinds.iter().position(|k| *k == "call").unwrap();
    assert_eq!(&kinds[call..call + 3], ["call", "result", "memory"]);
    assert!(log.0.contains(&"memory +build-and-test Run cargo test.".to_string()));
    assert_eq!(log.0.iter().filter(|l| l.starts_with("memory ")).count(), 1);
    // The result tells that the store was made (the lines of the home).
    let Event::Result { content, .. } = &session.events[call + 1] else {
        panic!("not a result");
    };
    assert!(content.starts_with("the store was made\nRemembered `build-and-test`."));
    // The index stays as it was for the session; the next step has the
    // write in its history (AGL-047, D2).
    assert!(script.runtimes.borrow()[1].is_empty());
    assert!(script.users.borrow()[1].contains("Remembered `build-and-test`."));
}

#[test]
fn a_memory_call_without_a_store_fails_for_everything_but_add() {
    let dir = TempDir::new();
    let script = Script::new(&[
        ("t", THOUGHT),
        (&memory_call(&[("action", "show"), ("name", "x")]), Stop::End),
        ("t", THOUGHT),
        (
            &memory_call(&[
                ("action", "add"),
                ("hook", "h"),
                ("text", "x"),
                ("title", "T"),
            ]),
            Stop::End,
        ),
        ("t", THOUGHT),
        ("Cannot.", Stop::End),
    ]);
    let (end, log, session) = turn_with_memory(&NoMemory, &script, &dir, "go");
    assert!(end.is_ok(), "{:?}", log.0);
    let results: Vec<(Outcome, &str)> = session
        .events
        .iter()
        .filter_map(|e| match e {
            Event::Result { outcome, content, .. } => Some((*outcome, content.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(results[0].0, Outcome::Fail);
    assert!(results[0].1.contains("has no entries yet"));
    // `add` registers the store; here there is none to register: a failure.
    assert_eq!(results[1].0, Outcome::Fail);
    assert!(!kinds(&session).contains(&"memory"));
}

#[test]
fn a_compaction_summary_is_kept_in_the_memory_directory_and_not_in_the_index() {
    let dir = TempDir::new();
    let memory = dir.0.join("memory");
    let default = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        (" The user said go; true ran. ", Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ])
    .with_counts(&[100, OVERFLOW, FITS]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    let mut agent = agent(&default, &script, &mut session, &dir, None);
    let home = DirMemory(memory.clone());
    agent.memory = &home;
    assert!(agent.turn("go", &mut log).is_ok());
    let id = session.id.clone();
    let summaries: Vec<_> = fs::read_dir(memory.join("summaries")).unwrap().flatten().collect();
    assert_eq!(summaries.len(), 1);
    let name = summaries[0].file_name().to_string_lossy().into_owned();
    assert!(name.ends_with(&format!("-{id}.md")), "{name}");
    assert_eq!(name.len(), "2026-10-21-".len() + id.len() + 3);
    assert_eq!(
        fs::read_to_string(summaries[0].path()).unwrap(),
        "The user said go; true ran.\n"
    );
    // Not in the index (M16): the prompt does not carry it.
    assert!(!memory.join("MEMORY.md").exists());
}

/// The lines of a session file of the given type.
fn lines_of(session: &Session, kind: &str) -> Vec<serde_json::Value> {
    let dir = session.media_dir();
    let path = dir
        .parent()
        .unwrap()
        .join(format!("{}.jsonl", session.id));
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|line| line["type"] == kind)
        .collect()
}

#[test]
fn the_session_file_holds_the_turn_and_the_history_does_not() {
    // AGL-046, D1, D9, D14, D15.
    let dir = TempDir::new();
    let function = Function::load(&[Path::new("/none"), Path::new("/none")],
        "fixture-minimal",
    )
    .unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        ("t2", THOUGHT),
        ("Done", Stop::End),
    ]);
    let (end, _, session) = run(&function, &script, &dir, "go");
    assert_eq!(end.unwrap(), TurnEnd::Answer("Done".into()));
    let transitions = lines_of(&session, "transition");
    assert!(!transitions.is_empty());
    assert!(transitions.iter().all(|line| line["turn"] == 1));
    assert!(transitions.iter().all(|line| line["schema"] == 1));
    assert_eq!(transitions[0]["from"], "Ready");
    assert_eq!(transitions[0]["to"], "Prefill");
    assert_eq!(transitions.last().unwrap()["to"], "Ready");
    // Each line starts where the last one ended.
    for pair in transitions.windows(2) {
        assert_eq!(pair[0]["to"], pair[1]["from"], "{pair:?}");
    }
    let steps = lines_of(&session, "step");
    assert!(!steps.is_empty());
    assert_eq!(steps[0]["step"], 1);
    assert_eq!(steps[0]["state"], "inference");
    assert_eq!(steps[0]["prompt_sha256"].as_str().unwrap().len(), 64);
    // Each part of the prompt is written when it changes: here, once.
    let inputs = lines_of(&session, "prompt_input");
    for kind in ["system", "tools", "sampling", "model"] {
        let count = inputs.iter().filter(|line| line["kind"] == kind).count();
        assert_eq!(count, 1, "{kind}");
    }
    // None of it is an event, and none of it is read back as one.
    let history = session.history();
    let reopened = Session::open(session.media_dir().parent().unwrap(), &session.id).unwrap();
    assert_eq!(reopened.events, session.events);
    assert_eq!(format!("{:?}", reopened.history()), format!("{history:?}"));
}

#[test]
fn a_part_of_the_prompt_is_written_again_only_when_it_changes() {
    // AGL-046, D14: a reopened session knows what it wrote.
    let dir = TempDir::new();
    let mut session = Session::create(&dir.0, "f", Path::new("/w")).unwrap();
    session.record_input("system", "one").unwrap();
    session.record_input("system", "one").unwrap();
    session.record_input("memory_index", "").unwrap();
    assert_eq!(lines_of(&session, "prompt_input").len(), 1);
    let mut reopened = Session::open(&dir.0, &session.id).unwrap();
    reopened.record_input("system", "one").unwrap();
    assert_eq!(lines_of(&reopened, "prompt_input").len(), 1);
    reopened.record_input("system", "two").unwrap();
    let inputs = lines_of(&reopened, "prompt_input");
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[1]["text"], "two");
}

#[test]
fn the_model_is_told_of_its_environment_after_the_system_text() {
    // AGL-048: the context and the session's file filled in, and the same at
    // every step, so the prompt's early part does not change.
    let dir = TempDir::new();
    let function = Function::load(&[Path::new("/none"), Path::new("/none")],
        "fixture-minimal",
    )
    .unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("true"), Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut turn = agent(&function, &script, &mut session, &dir, None);
    turn.context = 131_072;
    turn.about = Some("context {context}, file {session_log}");
    turn.turn("go", &mut Log::default()).unwrap();
    let file = session.file_path().display().to_string();
    let systems = script.systems.borrow();
    assert_eq!(systems.len(), 2);
    assert_eq!(systems[0], systems[1]);
    assert!(
        systems[0].ends_with(&format!("\n\ncontext 131072, file {file}")),
        "{}",
        systems[0]
    );
}

#[test]
fn a_long_output_names_its_file_beside_the_session_and_follows_the_context() {
    // AGL-049.
    let dir = TempDir::new();
    let function = Function::load(&[Path::new("/none"), Path::new("/none")],
        "fixture-minimal",
    )
    .unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&bash_call("seq 1 2000; echo LAST"), Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ]);
    let (end, _, session) = run(&function, &script, &dir, "go");
    assert!(end.is_ok());
    let content = session
        .events
        .iter()
        .find_map(|event| match event {
            Event::Result { content, .. } => Some(content.clone()),
            _ => None,
        })
        .unwrap();
    let file = session.output_file("c1");
    assert!(file.starts_with(session.file_path().parent().unwrap()));
    assert!(content.contains(&file.display().to_string()), "{content}");
    // The context of these tests is 16384, so the limit is 512 tokens, and
    // each counted part of this script's text fits: the window and the mark.
    assert!(content.len() <= 512 * 8 + 300, "{}", content.len());
    assert!(content.starts_with("1\n2\n") && content.ends_with("2000\nLAST\n"));
    assert!(fs::read_to_string(&file).unwrap().starts_with("1\n2\n3\n"));
}

#[test]
fn a_long_search_result_is_cut_and_kept_like_any_output() {
    // AGL-049: the context of these tests is 16384, so the limit is 512
    // tokens.
    let dir = TempDir::new();
    let script = Script::new(&[
        ("t1", THOUGHT),
        (&search_call(&[("language", "uk"), ("limit", "3"), ("query", "Київ"), ("source", "wikipedia")]), Stop::End),
        ("t2", THOUGHT),
        ("Done.", Stop::End),
    ]);
    let long = "1. Київ\n".to_owned() + &"результат ".repeat(3000) + "\nкінець";
    let search = FakeSearch::new(Outcome::Ok, &long);
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")], "fixture-minimal").unwrap();
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let end = agent_searching(&minimal, &script, &mut session, &dir, None, &search, false)
        .turn("what is Kyiv", &mut Log::default());
    assert!(matches!(end, Ok(TurnEnd::Answer(_))), "{end:?}");
    let content = session
        .events
        .iter()
        .find_map(|event| match event {
            Event::Result { content, .. } => Some(content.clone()),
            _ => None,
        })
        .unwrap();
    assert!(content.starts_with("1. Київ") && content.ends_with("кінець"));
    let file = session.output_file("c1");
    assert!(content.contains(&file.display().to_string()), "not told");
    assert_eq!(fs::read_to_string(&file).unwrap(), long);
}

#[test]
fn a_compaction_between_turns_does_not_ask_the_answered_question_again() {
    // F31 keeps the question of a turn that is going on; a question with its
    // answer is in the summary.
    let dir = TempDir::new();
    let minimal = Function::load(&[Path::new("/none"), Path::new("/none")],
        "fixture-minimal",
    )
    .unwrap();
    let script = Script::new(&[
        ("t1", THOUGHT),
        ("Answered.", Stop::End),
        (" The human asked; it was answered. ", Stop::End),
    ]);
    let mut session = Session::create(&dir.0.join("sessions"), "f", &dir.0).unwrap();
    let mut log = Log::default();
    let mut turn = agent(&minimal, &script, &mut session, &dir, None);
    turn.turn("the old question", &mut log).unwrap();
    assert_eq!(turn.compact(&mut log).unwrap(), Compaction::Done);
    let Some(Event::Compact { question, .. }) = session.events.last() else {
        panic!("{:?}", session.events.last());
    };
    assert_eq!(*question, None);
    assert!(
        session
            .history()
            .iter()
            .all(|message| !matches!(message, Message::User(_))),
        "the answered question is asked again"
    );
}

