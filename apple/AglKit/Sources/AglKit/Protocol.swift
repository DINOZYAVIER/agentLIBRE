// The mirror of `agentlibre-proto` (AGL-083, D9): what a client says to the
// daemon and what the daemon tells it, as the bridge passes it, one JSON
// message a WebSocket text frame. `crates/agentlibre-proto/fixtures` holds
// the contract; the tests decode every line of it.

import Foundation

/// The protocol's version, in `hello`.
public let protocolVersion: UInt32 = 1

/// What a client asks. The bridge passes `hello`, `sessions`, `subscribe`,
/// `history`, `say`, `stop`, `answer`, `transcribe`, `close`, and `open`
/// with `resume` only; any other closes the connection (D9, D21).
public enum Request: Equatable, Sendable {
    case hello(version: UInt32, human: Bool, lang: String, pid: UInt32)
    case open(Open)
    case sessions
    case subscribe(session: String?)
    case say(session: String, message: String, attached: [Attached], reasoning: String?)
    case stop(session: String)
    case remember(session: String, name: String, text: String, workspace: Bool)
    case remove(session: String, name: String)
    case look(session: String, look: Look)
    case rename(session: String, name: String)
    case new(session: String)
    case compact(session: String, reasoning: String?)
    case record(session: String, lines: [CommandRecord])
    case transcribe(dir: String, plane: String?, audio: Attached)
    case answer(question: UInt64, answer: String?)
    case close(session: String)
    case history(session: String)
}

extension Request: Codable {
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        let tag: String = try c.get("request")
        switch tag {
        case "hello":
            self = .hello(version: try c.get("version"), human: try c.get("human"),
                          lang: try c.get("lang"), pid: try c.get("pid"))
        case "open": self = .open(try Open(from: decoder))
        case "sessions": self = .sessions
        case "subscribe": self = .subscribe(session: try c.opt("session"))
        case "say":
            self = .say(session: try c.get("session"), message: try c.get("message"),
                        attached: try c.get("attached"), reasoning: try c.opt("reasoning"))
        case "stop": self = .stop(session: try c.get("session"))
        case "remember":
            self = .remember(session: try c.get("session"), name: try c.get("name"),
                             text: try c.get("text"), workspace: try c.get("workspace"))
        case "remove": self = .remove(session: try c.get("session"), name: try c.get("name"))
        case "look": self = .look(session: try c.get("session"), look: try c.get("look"))
        case "rename": self = .rename(session: try c.get("session"), name: try c.get("name"))
        case "new": self = .new(session: try c.get("session"))
        case "compact": self = .compact(session: try c.get("session"), reasoning: try c.opt("reasoning"))
        case "record": self = .record(session: try c.get("session"), lines: try c.get("lines"))
        case "transcribe":
            self = .transcribe(dir: try c.get("dir"), plane: try c.opt("plane"), audio: try c.get("audio"))
        case "answer": self = .answer(question: try c.get("question"), answer: try c.opt("answer"))
        case "close": self = .close(session: try c.get("session"))
        case "history": self = .history(session: try c.get("session"))
        default:
            throw DecodingError.dataCorruptedError(
                forKey: WireKey("request"), in: c, debugDescription: "no request \(tag)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        let tag = "request"
        switch self {
        case let .hello(version, human, lang, pid):
            try encoder.tagged(tag, "hello") {
                try $0.put(version, "version"); try $0.put(human, "human")
                try $0.put(lang, "lang"); try $0.put(pid, "pid")
            }
        case let .open(open):
            try encoder.tagged(tag, "open")
            try open.encode(to: encoder)
        case .sessions:
            try encoder.tagged(tag, "sessions")
        case let .subscribe(session):
            try encoder.tagged(tag, "subscribe") { try $0.opt(session, "session") }
        case let .say(session, message, attached, reasoning):
            try encoder.tagged(tag, "say") {
                try $0.put(session, "session"); try $0.put(message, "message")
                try $0.put(attached, "attached"); try $0.opt(reasoning, "reasoning")
            }
        case let .stop(session):
            try encoder.tagged(tag, "stop") { try $0.put(session, "session") }
        case let .remember(session, name, text, workspace):
            try encoder.tagged(tag, "remember") {
                try $0.put(session, "session"); try $0.put(name, "name")
                try $0.put(text, "text"); try $0.put(workspace, "workspace")
            }
        case let .remove(session, name):
            try encoder.tagged(tag, "remove") { try $0.put(session, "session"); try $0.put(name, "name") }
        case let .look(session, look):
            try encoder.tagged(tag, "look") { try $0.put(session, "session"); try $0.put(look, "look") }
        case let .rename(session, name):
            try encoder.tagged(tag, "rename") { try $0.put(session, "session"); try $0.put(name, "name") }
        case let .new(session):
            try encoder.tagged(tag, "new") { try $0.put(session, "session") }
        case let .compact(session, reasoning):
            try encoder.tagged(tag, "compact") {
                try $0.put(session, "session"); try $0.opt(reasoning, "reasoning")
            }
        case let .record(session, lines):
            try encoder.tagged(tag, "record") { try $0.put(session, "session"); try $0.put(lines, "lines") }
        case let .transcribe(dir, plane, audio):
            try encoder.tagged(tag, "transcribe") {
                try $0.put(dir, "dir"); try $0.opt(plane, "plane"); try $0.put(audio, "audio")
            }
        case let .answer(question, answer):
            try encoder.tagged(tag, "answer") { try $0.put(question, "question"); try $0.opt(answer, "answer") }
        case let .close(session):
            try encoder.tagged(tag, "close") { try $0.put(session, "session") }
        case let .history(session):
            try encoder.tagged(tag, "history") { try $0.put(session, "session") }
        }
    }
}

/// What `open` names. Through the bridge, `resume` is required (D9).
public struct Open: Equatable, Sendable, Codable {
    public var dir: String
    public var plane: String?
    /// `last`, a name, an id or the start of one.
    public var resume: String?
    public var function: String?
    public var reasoning: String?
    public var yes: Bool
    public var oneRequest: Bool
    public var startServer: Bool

    public init(dir: String, plane: String? = nil, resume: String? = nil, function: String? = nil,
                reasoning: String? = nil, yes: Bool = false, oneRequest: Bool = false,
                startServer: Bool = false) {
        self.dir = dir
        self.plane = plane
        self.resume = resume
        self.function = function
        self.reasoning = reasoning
        self.yes = yes
        self.oneRequest = oneRequest
        self.startServer = startServer
    }

    enum CodingKeys: String, CodingKey {
        case dir, plane, resume, function, reasoning, yes
        case oneRequest = "one_request"
        case startServer = "start_server"
    }
}

/// What `look` looks at.
public enum Look: Equatable, Sendable, Codable {
    case list
    case show(name: String)

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        switch v.tag {
        case "list": self = .list
        case "show": self = .show(name: try v.fields().get("name"))
        default: throw v.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case .list: try encoder.unit("list")
        case let .show(name): try encoder.fields("show") { try $0.put(name, "name") }
        }
    }
}

/// What the daemon answers and sends. `sent`, `done` and `question` come
/// unasked; the others answer a request.
public enum Reply: Equatable, Sendable {
    case hello(version: UInt32, pid: UInt32)
    /// A request refused, in the client's language.
    case refused(error: String)
    case ok
    case opened(Opened)
    case sessions([SessionInfo])
    case transcribed(text: String)
    case history(session: String, events: [Event])
    case sent(session: String, sent: Sent)
    /// `yours` when this client sent the command.
    case done(session: String, done: Done, yours: Bool)
    case question(question: UInt64, session: String, ask: Ask, text: String)
}

extension Reply: Codable {
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        let tag: String = try c.get("reply")
        switch tag {
        case "hello": self = .hello(version: try c.get("version"), pid: try c.get("pid"))
        case "refused": self = .refused(error: try c.get("error"))
        case "ok": self = .ok
        case "opened": self = .opened(try Opened(from: decoder))
        case "sessions": self = .sessions(try c.get("sessions"))
        case "transcribed": self = .transcribed(text: try c.get("text"))
        case "history": self = .history(session: try c.get("session"), events: try c.get("events"))
        case "sent": self = .sent(session: try c.get("session"), sent: try c.get("sent"))
        case "done": self = .done(session: try c.get("session"), done: try c.get("done"), yours: try c.get("yours"))
        case "question":
            self = .question(question: try c.get("question"), session: try c.get("session"),
                             ask: try c.get("ask"), text: try c.get("text"))
        default:
            throw DecodingError.dataCorruptedError(
                forKey: WireKey("reply"), in: c, debugDescription: "no reply \(tag)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        let tag = "reply"
        switch self {
        case let .hello(version, pid):
            try encoder.tagged(tag, "hello") { try $0.put(version, "version"); try $0.put(pid, "pid") }
        case let .refused(error):
            try encoder.tagged(tag, "refused") { try $0.put(error, "error") }
        case .ok:
            try encoder.tagged(tag, "ok")
        case let .opened(opened):
            try encoder.tagged(tag, "opened")
            try opened.encode(to: encoder)
        case let .sessions(sessions):
            try encoder.tagged(tag, "sessions") { try $0.put(sessions, "sessions") }
        case let .transcribed(text):
            try encoder.tagged(tag, "transcribed") { try $0.put(text, "text") }
        case let .history(session, events):
            try encoder.tagged(tag, "history") { try $0.put(session, "session"); try $0.put(events, "events") }
        case let .sent(session, sent):
            try encoder.tagged(tag, "sent") { try $0.put(session, "session"); try $0.put(sent, "sent") }
        case let .done(session, done, yours):
            try encoder.tagged(tag, "done") {
                try $0.put(session, "session"); try $0.put(done, "done"); try $0.put(yours, "yours")
            }
        case let .question(question, session, ask, text):
            try encoder.tagged(tag, "question") {
                try $0.put(question, "question"); try $0.put(session, "session")
                try $0.put(ask, "ask"); try $0.put(text, "text")
            }
        }
    }
}

/// A plane's question.
public enum Ask: String, Equatable, Sendable, Codable {
    /// Yes or no: `y` or `yes` agrees.
    case yes
    /// A line of text.
    case line
}

/// A session as `open` made or resumed it.
public struct Opened: Equatable, Sendable, Codable {
    public var session: SessionView
    public var resumed: Bool
    public var function: String
    public var workspace: String
    public var serverURL: String
    public var context: Int?
    public var reasoning: String?

    enum CodingKeys: String, CodingKey {
        case session, resumed, function, workspace, context, reasoning
        case serverURL = "server_url"
    }
}

/// A session the daemon holds.
public struct SessionInfo: Equatable, Sendable, Codable, Identifiable {
    public var id: String
    public var name: String?
    public var plane: String?
    public var workspace: String
    public var function: String
    public var pids: [UInt32]
    public var busy: Bool
}

/// What a plane sends while it takes a command.
public enum Sent: Equatable, Sendable, Codable {
    case report(Report)
    /// A line of the server's start or of the transcription.
    case line(String)
    /// The server answered, with a context of this many tokens.
    case context(Int)
    /// The session's media of each kind: image, video, audio.
    case stored([UInt32])
    /// The turn is over.
    case over

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        switch v.tag {
        case "report": self = .report(try v.value())
        case "line": self = .line(try v.value())
        case "context": self = .context(try v.value())
        case "stored": self = .stored(try v.value())
        case "over": self = .over
        default: throw v.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case let .report(report): try encoder.newtype("report", report)
        case let .line(line): try encoder.newtype("line", line)
        case let .context(context): try encoder.newtype("context", context)
        case let .stored(stored): try encoder.newtype("stored", stored)
        case .over: try encoder.unit("over")
        }
    }
}

/// The end of a command.
public struct Done: Equatable, Sendable, Codable {
    /// A message's turn; an error in the client's language.
    public var turn: Fallible<TurnEnd>?
    /// Why a turn stopped, in the words of its Function.
    public var why: String?
    /// What a slash command said.
    public var said: Fallible<Said>?
    public var session: SessionView
}

/// A session as a client holds it after a command.
public struct SessionView: Equatable, Sendable, Codable {
    public var id: String
    public var name: String?
    public var plane: String?
    /// The directory of its outputs.
    public var outputs: String
    /// The state of an unfinished turn.
    public var unfinished: String?
    /// The media of each kind: image, video, audio.
    public var media: [UInt32]
}

/// How a turn ended.
public enum TurnEnd: Equatable, Sendable, Codable {
    case answer(String)
    case stopped(StopReason)

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        switch v.tag {
        case "answer": self = .answer(try v.value())
        case "stopped": self = .stopped(try v.value())
        default: throw v.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case let .answer(text): try encoder.newtype("answer", text)
        case let .stopped(reason): try encoder.newtype("stopped", reason)
        }
    }
}

/// What a slash command did.
public struct Said: Equatable, Sendable, Codable {
    public var lines: [Told]
    public var memory: MemoryWrite?
    public var content: String?
    public var failed: Bool
    public var interrupted: Bool
    public var recordError: String?

    enum CodingKeys: String, CodingKey {
        case lines, memory, content, failed, interrupted
        case recordError = "record_error"
    }
}

/// A line a slash command says.
public enum Told: Equatable, Sendable, Codable {
    case output(String)
    case notice(String)
    case refusal(String)
    case fault(String)
    case pending(String)

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        let text: String = try v.value()
        switch v.tag {
        case "output": self = .output(text)
        case "notice": self = .notice(text)
        case "refusal": self = .refusal(text)
        case "fault": self = .fault(text)
        case "pending": self = .pending(text)
        default: throw v.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case let .output(text): try encoder.newtype("output", text)
        case let .notice(text): try encoder.newtype("notice", text)
        case let .refusal(text): try encoder.newtype("refusal", text)
        case let .fault(text): try encoder.newtype("fault", text)
        case let .pending(text): try encoder.newtype("pending", text)
        }
    }
}

/// A write of the memory.
public struct MemoryWrite: Equatable, Sendable, Codable {
    public var name: String
    public var kind: MemoryKind
    public var text: String?
}

public enum MemoryKind: String, Equatable, Sendable, Codable {
    case added, edited, removed
}

/// What a turn tells as it goes.
public enum Report: Equatable, Sendable, Codable {
    case event(Event)
    case prefill
    case thinking(String)
    case thinkingDone
    case actionStarted
    case actionText(String)
    case stirred(attempt: UInt32, max: UInt32, error: String)
    case compacting
    case compacted
    case compactFailed
    case contextUsed(Int)
    case decoded(Int)
    case promptProgress(PromptProgress)
    case promptRead(Prefill)
    case stepStarted(StepRecord)
    case transition(Transition)

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        switch v.tag {
        case "event": self = .event(try v.value())
        case "prefill": self = .prefill
        case "thinking": self = .thinking(try v.value())
        case "thinking_done": self = .thinkingDone
        case "action_started": self = .actionStarted
        case "action_text": self = .actionText(try v.value())
        case "stirred":
            let f = try v.fields()
            self = .stirred(attempt: try f.get("attempt"), max: try f.get("max"), error: try f.get("error"))
        case "compacting": self = .compacting
        case "compacted": self = .compacted
        case "compact_failed": self = .compactFailed
        case "context_used": self = .contextUsed(try v.value())
        case "decoded": self = .decoded(try v.value())
        case "prompt_progress": self = .promptProgress(try v.value())
        case "prompt_read": self = .promptRead(try v.value())
        case "step_started": self = .stepStarted(try v.value())
        case "transition": self = .transition(try v.value())
        default: throw v.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case let .event(event): try encoder.newtype("event", event)
        case .prefill: try encoder.unit("prefill")
        case let .thinking(text): try encoder.newtype("thinking", text)
        case .thinkingDone: try encoder.unit("thinking_done")
        case .actionStarted: try encoder.unit("action_started")
        case let .actionText(text): try encoder.newtype("action_text", text)
        case let .stirred(attempt, max, error):
            try encoder.fields("stirred") {
                try $0.put(attempt, "attempt"); try $0.put(max, "max"); try $0.put(error, "error")
            }
        case .compacting: try encoder.unit("compacting")
        case .compacted: try encoder.unit("compacted")
        case .compactFailed: try encoder.unit("compact_failed")
        case let .contextUsed(tokens): try encoder.newtype("context_used", tokens)
        case let .decoded(tokens): try encoder.newtype("decoded", tokens)
        case let .promptProgress(progress): try encoder.newtype("prompt_progress", progress)
        case let .promptRead(prefill): try encoder.newtype("prompt_read", prefill)
        case let .stepStarted(step): try encoder.newtype("step_started", step)
        case let .transition(transition): try encoder.newtype("transition", transition)
        }
    }
}

/// An event of a session: what `history` gives and a turn reports.
public enum Event: Equatable, Sendable, Codable {
    case user(String)
    /// A flow's wake delivered to this session (AGL-121, D44, D55): the
    /// flow that woke and the line it sent.
    case wake(flow: String, text: String)
    case state(String)
    case thinking(String)
    case call(text: String?, call: ToolCall, summary: String?)
    case result(id: String, outcome: Outcome, content: String)
    case forge(name: String, kind: ForgeKind, section: String?)
    case answer(String)
    case cutOff(CutOff)
    case stir(attempt: UInt32, error: String)
    case stop(StopReason)
    case memory(name: String, kind: MemoryKind, text: String?)
    case media(Media)
    case compact(summary: String, question: String?)
    case command(CommandRecord)

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        switch v.tag {
        case "user": self = .user(try v.value())
        case "wake":
            let f = try v.fields()
            self = .wake(flow: try f.get("flow"), text: try f.get("text"))
        case "state": self = .state(try v.value())
        case "thinking": self = .thinking(try v.value())
        case "call":
            let f = try v.fields()
            self = .call(text: try f.opt("text"), call: try f.get("call"), summary: try f.opt("summary"))
        case "result":
            let f = try v.fields()
            self = .result(id: try f.get("id"), outcome: try f.get("outcome"), content: try f.get("content"))
        case "forge":
            let f = try v.fields()
            self = .forge(name: try f.get("name"), kind: try f.get("kind"), section: try f.opt("section"))
        case "answer": self = .answer(try v.value())
        case "cut_off": self = .cutOff(try v.value())
        case "stir":
            let f = try v.fields()
            self = .stir(attempt: try f.get("attempt"), error: try f.get("error"))
        case "stop": self = .stop(try v.value())
        case "memory":
            let f = try v.fields()
            self = .memory(name: try f.get("name"), kind: try f.get("kind"), text: try f.opt("text"))
        case "media": self = .media(try v.value())
        case "compact":
            let f = try v.fields()
            self = .compact(summary: try f.get("summary"), question: try f.opt("question"))
        case "command": self = .command(try v.value())
        default: throw v.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case let .user(text): try encoder.newtype("user", text)
        case let .wake(flow, text):
            try encoder.fields("wake") { try $0.put(flow, "flow"); try $0.put(text, "text") }
        case let .state(state): try encoder.newtype("state", state)
        case let .thinking(text): try encoder.newtype("thinking", text)
        case let .call(text, call, summary):
            try encoder.fields("call") {
                try $0.opt(text, "text"); try $0.put(call, "call"); try $0.opt(summary, "summary")
            }
        case let .result(id, outcome, content):
            try encoder.fields("result") {
                try $0.put(id, "id"); try $0.put(outcome, "outcome"); try $0.put(content, "content")
            }
        case let .forge(name, kind, section):
            try encoder.fields("forge") {
                try $0.put(name, "name"); try $0.put(kind, "kind"); try $0.opt(section, "section")
            }
        case let .answer(text): try encoder.newtype("answer", text)
        case let .cutOff(cut): try encoder.newtype("cut_off", cut)
        case let .stir(attempt, error):
            try encoder.fields("stir") { try $0.put(attempt, "attempt"); try $0.put(error, "error") }
        case let .stop(reason): try encoder.newtype("stop", reason)
        case let .memory(name, kind, text):
            try encoder.fields("memory") {
                try $0.put(name, "name"); try $0.put(kind, "kind"); try $0.opt(text, "text")
            }
        case let .media(media): try encoder.newtype("media", media)
        case let .compact(summary, question):
            try encoder.fields("compact") { try $0.put(summary, "summary"); try $0.opt(question, "question") }
        case let .command(line): try encoder.newtype("command", line)
        }
    }
}

public struct ToolCall: Equatable, Sendable, Codable {
    public var id: String
    public var name: String
    public var args: [Arg]
}

/// A tool call's argument: on the wire, `[name, value]`.
public struct Arg: Equatable, Sendable, Codable {
    public var name: String
    public var value: Value

    public init(name: String, value: Value) {
        self.name = name
        self.value = value
    }

    public init(from decoder: Decoder) throws {
        var c = try decoder.unkeyedContainer()
        name = try c.decode(String.self)
        value = try c.decode(Value.self)
        guard c.isAtEnd else {
            throw DecodingError.dataCorruptedError(in: c, debugDescription: "an argument is a pair")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.unkeyedContainer()
        try c.encode(name)
        try c.encode(value)
    }
}

public enum Value: Equatable, Sendable, Codable {
    case text(String)
    case int(Int64)

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        switch v.tag {
        case "text": self = .text(try v.value())
        case "int": self = .int(try v.value())
        default: throw v.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case let .text(text): try encoder.newtype("text", text)
        case let .int(int): try encoder.newtype("int", int)
        }
    }
}

public enum Outcome: String, Equatable, Sendable, Codable {
    case ok, fail, timeout, interrupted
}

public enum StopReason: String, Equatable, Sendable, Codable {
    case stepLimit = "step_limit"
    case contextFull = "context_full"
    case serverError = "server_error"
    case interrupted
    case stirLimit = "stir_limit"
}

public enum ForgeKind: String, Equatable, Sendable, Codable {
    case created, edited, appended, removed
    case statusChanged = "status_changed"
    case renamed
}

public struct CutOff: Equatable, Sendable, Codable {
    public var limit: UInt32
    public var thinking: UInt32?
    public var discarded: UInt32
    public var call: Bool
}

public enum MediaKind: String, Equatable, Sendable, Codable {
    case image, video, audio
}

public struct Media: Equatable, Sendable, Codable {
    public var kind: MediaKind
    public var number: UInt32
    public var sha256: String
    public var ext: String
    public var name: String
    public var transcript: String?
    public var frames: [Frame]
}

public struct Frame: Equatable, Sendable, Codable {
    public var at: Double
    public var sha256: String
}

/// A command run at the prompt, as the session records it.
public struct CommandRecord: Equatable, Sendable, Codable {
    public var line: String
    public var failed: Bool
    public var output: String?

    public init(line: String, failed: Bool, output: String?) {
        self.line = line
        self.failed = failed
        self.output = output
    }
}

public struct PromptProgress: Equatable, Sendable, Codable {
    public var total: Int
    public var cache: Int
    public var processed: Int
    public var timeMs: UInt64

    enum CodingKeys: String, CodingKey {
        case total, cache, processed
        case timeMs = "time_ms"
    }
}

public struct Prefill: Equatable, Sendable, Codable {
    public var tokens: Int
    public var ms: Double
}

public struct StepRecord: Equatable, Sendable, Codable {
    public var state: String
    public var promptSha256: String
    public var promptTokens: Int
    public var think: Bool
    public var thinkBudget: Int
    public var actionBudget: UInt32
    public var context: Int
    public var stirred: Bool
    public var reasoning: String

    enum CodingKeys: String, CodingKey {
        case state, think, context, stirred, reasoning
        case promptSha256 = "prompt_sha256"
        case promptTokens = "prompt_tokens"
        case thinkBudget = "think_budget"
        case actionBudget = "action_budget"
    }
}

public enum Phase: Equatable, Sendable, Codable {
    case ready
    case startingServer
    case transcribing
    case prefill
    case thinking
    case writing
    case running(String)
    case compacting
    case retry(attempt: UInt32, max: UInt32)

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        switch v.tag {
        case "ready": self = .ready
        case "starting_server": self = .startingServer
        case "transcribing": self = .transcribing
        case "prefill": self = .prefill
        case "thinking": self = .thinking
        case "writing": self = .writing
        case "running": self = .running(try v.value())
        case "compacting": self = .compacting
        case "retry":
            let f = try v.fields()
            self = .retry(attempt: try f.get("attempt"), max: try f.get("max"))
        default: throw v.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case .ready: try encoder.unit("ready")
        case .startingServer: try encoder.unit("starting_server")
        case .transcribing: try encoder.unit("transcribing")
        case .prefill: try encoder.unit("prefill")
        case .thinking: try encoder.unit("thinking")
        case .writing: try encoder.unit("writing")
        case let .running(tool): try encoder.newtype("running", tool)
        case .compacting: try encoder.unit("compacting")
        case let .retry(attempt, max):
            try encoder.fields("retry") { try $0.put(attempt, "attempt"); try $0.put(max, "max") }
        }
    }
}

public enum PhaseEvent: Equatable, Sendable, Codable {
    case serverStart
    case transcribe
    case stepStart
    case firstThinking
    case firstText
    case toolStart(tool: String)
    case toolEnd(Outcome)
    case compactStart
    case compacted
    case compactFailed
    case cutOff
    case stir(attempt: UInt32, max: UInt32)
    case answer
    case stop(StopReason)
    case failed
    case idle

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        switch v.tag {
        case "server_start": self = .serverStart
        case "transcribe": self = .transcribe
        case "step_start": self = .stepStart
        case "first_thinking": self = .firstThinking
        case "first_text": self = .firstText
        case "tool_start": self = .toolStart(tool: try v.fields().get("tool"))
        case "tool_end": self = .toolEnd(try v.value())
        case "compact_start": self = .compactStart
        case "compacted": self = .compacted
        case "compact_failed": self = .compactFailed
        case "cut_off": self = .cutOff
        case "stir":
            let f = try v.fields()
            self = .stir(attempt: try f.get("attempt"), max: try f.get("max"))
        case "answer": self = .answer
        case "stop": self = .stop(try v.value())
        case "failed": self = .failed
        case "idle": self = .idle
        default: throw v.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case .serverStart: try encoder.unit("server_start")
        case .transcribe: try encoder.unit("transcribe")
        case .stepStart: try encoder.unit("step_start")
        case .firstThinking: try encoder.unit("first_thinking")
        case .firstText: try encoder.unit("first_text")
        case let .toolStart(tool): try encoder.fields("tool_start") { try $0.put(tool, "tool") }
        case let .toolEnd(outcome): try encoder.newtype("tool_end", outcome)
        case .compactStart: try encoder.unit("compact_start")
        case .compacted: try encoder.unit("compacted")
        case .compactFailed: try encoder.unit("compact_failed")
        case .cutOff: try encoder.unit("cut_off")
        case let .stir(attempt, max):
            try encoder.fields("stir") { try $0.put(attempt, "attempt"); try $0.put(max, "max") }
        case .answer: try encoder.unit("answer")
        case let .stop(reason): try encoder.newtype("stop", reason)
        case .failed: try encoder.unit("failed")
        case .idle: try encoder.unit("idle")
        }
    }
}

public struct Transition: Equatable, Sendable, Codable {
    public var from: Phase
    public var to: Phase
    public var event: PhaseEvent
    /// The time spent in `from`, in microseconds.
    public var micros: UInt64
    public var violation: Bool
}

/// A medium a message names: its bytes in base64.
public struct Attached: Equatable, Sendable, Codable {
    public var number: UInt32
    public var kind: MediaKind
    public var name: String
    public var ext: String
    public var base64: String

    public init(number: UInt32, kind: MediaKind, name: String, ext: String, base64: String) {
        self.number = number
        self.kind = kind
        self.name = name
        self.ext = ext
        self.base64 = base64
    }

    /// An audio recorded on the device.
    public static func audio(_ data: Data, name: String, ext: String) -> Attached {
        Attached(number: 1, kind: .audio, name: name, ext: ext, base64: data.base64EncodedString())
    }
}
