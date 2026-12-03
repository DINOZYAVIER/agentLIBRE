// The mirror of `agentlibre-proto` (AGL-083, D9): what a client says to the
// daemon and what the daemon tells it, as the bridge passes it, one JSON
// message a WebSocket text frame. `crates/agentlibre-proto/fixtures` holds
// the contract; the tests decode every line of it.

import Foundation

/// The protocol's version, in `hello`.
public let protocolVersion: UInt32 = 1

/// What a client asks. The bridge passes `hello`, `sessions`, `subscribe`,
/// `history`, `say`, `stop`, `answer`, `transcribe` with no `prompt`,
/// `close`, `past`, `open` with `resume` only (D9, D21), and a session's own
/// commands: `new`, `rename`, `compact`, `queue`, `unqueue`, `look`,
/// `remove`, `remember` (AGL-173, D7); any other closes the connection.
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
    case transcribe(session: String, audio: Attached, prompt: String?)
    case answer(question: UInt64, answer: String?)
    case close(session: String)
    case history(session: String)
    /// The messages that wait in the run's inbox; the answer is `inbox`.
    case queue(session: String)
    /// Takes messages out of that inbox; the answer is the new `inbox`.
    case unqueue(session: String, target: UnqueueTarget)
    case end(session: String, reason: EndReason)
    case daemonRestart
    case flow(plane: String, verb: FlowVerb)
    /// The past sessions, the newest first.
    case past(dir: String?, plane: String?, limit: Int)
    case planes(dir: String, name: String?)
    case functions(dir: String, plane: String?)
    case function(dir: String, plane: String?, verb: FunctionVerb)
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
            self = .transcribe(session: try c.get("session"), audio: try c.get("audio"), prompt: try c.opt("prompt"))
        case "answer": self = .answer(question: try c.get("question"), answer: try c.opt("answer"))
        case "close": self = .close(session: try c.get("session"))
        case "history": self = .history(session: try c.get("session"))
        case "queue": self = .queue(session: try c.get("session"))
        case "unqueue": self = .unqueue(session: try c.get("session"), target: try c.get("target"))
        case "end": self = .end(session: try c.get("session"), reason: try c.get("reason"))
        case "daemon_restart": self = .daemonRestart
        case "flow": self = .flow(plane: try c.get("plane"), verb: try c.get("verb"))
        case "past": self = .past(dir: try c.opt("dir"), plane: try c.opt("plane"), limit: try c.get("limit"))
        case "planes": self = .planes(dir: try c.get("dir"), name: try c.opt("name"))
        case "functions": self = .functions(dir: try c.get("dir"), plane: try c.opt("plane"))
        case "function":
            self = .function(dir: try c.get("dir"), plane: try c.opt("plane"), verb: try c.get("verb"))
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
        case let .transcribe(session, audio, prompt):
            try encoder.tagged(tag, "transcribe") {
                try $0.put(session, "session"); try $0.put(audio, "audio"); try $0.some(prompt, "prompt")
            }
        case let .answer(question, answer):
            try encoder.tagged(tag, "answer") { try $0.put(question, "question"); try $0.opt(answer, "answer") }
        case let .close(session):
            try encoder.tagged(tag, "close") { try $0.put(session, "session") }
        case let .history(session):
            try encoder.tagged(tag, "history") { try $0.put(session, "session") }
        case let .queue(session):
            try encoder.tagged(tag, "queue") { try $0.put(session, "session") }
        case let .unqueue(session, target):
            try encoder.tagged(tag, "unqueue") { try $0.put(session, "session"); try $0.put(target, "target") }
        case let .end(session, reason):
            try encoder.tagged(tag, "end") { try $0.put(session, "session"); try $0.put(reason, "reason") }
        case .daemonRestart:
            try encoder.tagged(tag, "daemon_restart")
        case let .flow(plane, verb):
            try encoder.tagged(tag, "flow") { try $0.put(plane, "plane"); try $0.put(verb, "verb") }
        case let .past(dir, plane, limit):
            try encoder.tagged(tag, "past") {
                try $0.opt(dir, "dir"); try $0.opt(plane, "plane"); try $0.put(limit, "limit")
            }
        case let .planes(dir, name):
            try encoder.tagged(tag, "planes") { try $0.put(dir, "dir"); try $0.opt(name, "name") }
        case let .functions(dir, plane):
            try encoder.tagged(tag, "functions") { try $0.put(dir, "dir"); try $0.opt(plane, "plane") }
        case let .function(dir, plane, verb):
            try encoder.tagged(tag, "function") {
                try $0.put(dir, "dir"); try $0.opt(plane, "plane"); try $0.put(verb, "verb")
            }
        }
    }
}

/// What `unqueue` takes: one message by its id, or all of them.
public enum UnqueueTarget: Equatable, Sendable, Codable {
    case one(id: UInt64)
    case all

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        let tag: String = try c.get("target")
        switch tag {
        case "one": self = .one(id: try c.get("id"))
        case "all": self = .all
        default:
            throw DecodingError.dataCorruptedError(forKey: WireKey("target"), in: c, debugDescription: "no target \(tag)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case let .one(id): try encoder.tagged("target", "one") { try $0.put(id, "id") }
        case .all: try encoder.tagged("target", "all")
        }
    }
}

/// A message of a run's inbox.
public struct InboxMessage: Equatable, Sendable, Codable, Identifiable {
    public var id: UInt64
    public var text: String
}

/// Why a REPL ended.
public enum EndReason: String, Equatable, Sendable, Codable {
    case eof, eio, hup
}

/// A verb of a plane's flows.
public enum FlowVerb: Equatable, Sendable, Codable {
    case list
    case start(name: String)
    case stop(name: String)
    case status(name: String)
    case reset(name: String)
    case message(name: String, event: String)

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        let tag: String = try c.get("verb")
        switch tag {
        case "list": self = .list
        case "start": self = .start(name: try c.get("name"))
        case "stop": self = .stop(name: try c.get("name"))
        case "status": self = .status(name: try c.get("name"))
        case "reset": self = .reset(name: try c.get("name"))
        case "message": self = .message(name: try c.get("name"), event: try c.get("event"))
        default:
            throw DecodingError.dataCorruptedError(forKey: WireKey("verb"), in: c, debugDescription: "no verb \(tag)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case .list: try encoder.tagged("verb", "list")
        case let .start(name): try encoder.tagged("verb", "start") { try $0.put(name, "name") }
        case let .stop(name): try encoder.tagged("verb", "stop") { try $0.put(name, "name") }
        case let .status(name): try encoder.tagged("verb", "status") { try $0.put(name, "name") }
        case let .reset(name): try encoder.tagged("verb", "reset") { try $0.put(name, "name") }
        case let .message(name, event):
            try encoder.tagged("verb", "message") { try $0.put(name, "name"); try $0.put(event, "event") }
        }
    }
}

/// A verb of a Function.
public enum FunctionVerb: Equatable, Sendable, Codable {
    case show(name: String)
    case check(name: String)
    case new(name: String, from: String)
    case delete(name: String)

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: WireKey.self)
        let tag: String = try c.get("verb")
        switch tag {
        case "show": self = .show(name: try c.get("name"))
        case "check": self = .check(name: try c.get("name"))
        case "new": self = .new(name: try c.get("name"), from: try c.get("from"))
        case "delete": self = .delete(name: try c.get("name"))
        default:
            throw DecodingError.dataCorruptedError(forKey: WireKey("verb"), in: c, debugDescription: "no verb \(tag)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case let .show(name): try encoder.tagged("verb", "show") { try $0.put(name, "name") }
        case let .check(name): try encoder.tagged("verb", "check") { try $0.put(name, "name") }
        case let .new(name, from):
            try encoder.tagged("verb", "new") { try $0.put(name, "name"); try $0.put(from, "from") }
        case let .delete(name): try encoder.tagged("verb", "delete") { try $0.put(name, "name") }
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
    /// The audio's text and, when whisper heard it, its words.
    case transcribed(text: String, words: [Word])
    /// A session's past, the turn that runs too: its events, the phases of
    /// its steps, and what the running turn is writing.
    case history(session: String, events: [Event], transitions: [PhaseTime], writing: Writing)
    /// What a flow verb answered.
    case text(plane: String, said: Said)
    case past([PastSession])
    case planes([String])
    case functions([FunctionEntry])
    case function(FunctionView)
    case sent(session: String, sent: Sent)
    /// `yours` when this client sent the command.
    case done(session: String, done: Done, yours: Bool)
    /// The messages that wait in a session's run inbox, the oldest first.
    case inbox(session: String, entries: [InboxMessage])
    /// A `say` that came while a turn ran entered it at the next step.
    case entered(session: String)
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
        case "transcribed": self = .transcribed(text: try c.get("text"), words: try c.opt("words") ?? [])
        case "history":
            self = .history(session: try c.get("session"), events: try c.get("events"),
                            transitions: try c.opt("transitions") ?? [],
                            writing: try c.opt("writing") ?? Writing())
        case "text": self = .text(plane: try c.get("plane"), said: try c.get("said"))
        case "past": self = .past(try c.get("sessions"))
        case "planes": self = .planes(try c.get("planes"))
        case "functions": self = .functions(try c.get("functions"))
        case "function": self = .function(try FunctionView(from: decoder))
        case "inbox": self = .inbox(session: try c.get("session"), entries: try c.get("entries"))
        case "entered": self = .entered(session: try c.get("session"))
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
        case let .transcribed(text, words):
            try encoder.tagged(tag, "transcribed") { try $0.put(text, "text"); try $0.many(words, "words") }
        case let .history(session, events, transitions, writing):
            try encoder.tagged(tag, "history") {
                try $0.put(session, "session"); try $0.put(events, "events")
                try $0.many(transitions, "transitions")
                if !writing.isEmpty { try $0.put(writing, "writing") }
            }
        case let .text(plane, said):
            try encoder.tagged(tag, "text") { try $0.put(plane, "plane"); try $0.put(said, "said") }
        case let .past(sessions):
            try encoder.tagged(tag, "past") { try $0.put(sessions, "sessions") }
        case let .planes(planes):
            try encoder.tagged(tag, "planes") { try $0.put(planes, "planes") }
        case let .functions(functions):
            try encoder.tagged(tag, "functions") { try $0.put(functions, "functions") }
        case let .function(view):
            try encoder.tagged(tag, "function")
            try view.encode(to: encoder)
        case let .inbox(session, entries):
            try encoder.tagged(tag, "inbox") { try $0.put(session, "session"); try $0.put(entries, "entries") }
        case let .entered(session):
            try encoder.tagged(tag, "entered") { try $0.put(session, "session") }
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

/// A word whisper heard, from `startMs` to `endMs` of the audio sent.
public struct Word: Equatable, Sendable, Codable {
    public var text: String
    public var startMs: UInt32
    public var endMs: UInt32

    enum CodingKeys: String, CodingKey {
        case text
        case startMs = "start_ms"
        case endMs = "end_ms"
    }
}

/// What a running turn is writing: the pieces no event holds yet.
public struct Writing: Equatable, Sendable, Codable {
    public var thinking: String
    public var text: String

    public init(thinking: String = "", text: String = "") {
        self.thinking = thinking
        self.text = text
    }

    public var isEmpty: Bool { thinking.isEmpty && text.isEmpty }
}

/// A phase of a step of the past and its time.
public struct PhaseTime: Equatable, Sendable, Codable {
    public var turn: Int
    public var step: Int
    public var from: String
    public var to: String
    public var event: String
    public var ms: UInt64
    public var tokens: UInt64?
    public var tool: String?

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: WireKey.self)
        try c.put(turn, "turn"); try c.put(step, "step"); try c.put(from, "from"); try c.put(to, "to")
        try c.put(event, "event"); try c.put(ms, "ms"); try c.some(tokens, "tokens"); try c.some(tool, "tool")
    }
}

/// A past session: what `agl --resume` lists of it, and where it was.
public struct PastSession: Equatable, Sendable, Codable, Identifiable {
    public var id: String
    public var time: String
    public var name: String?
    /// The first line of its first message, short.
    public var first: String
    public var workspace: String
    public var plane: String?
}

/// A Function of the list.
public struct FunctionEntry: Equatable, Sendable, Codable {
    public var name: String
    public var source: FunctionSource
    public var shadows: [FunctionSource]
    public var kind: String
    public var model: String?
    public var description: String?
    public var error: String?
    public var current: Bool
}

public enum FunctionSource: String, Equatable, Sendable, Codable {
    case plane, workspace, user
    case builtIn = "built_in"
}

/// What a verb of a Function says.
public struct FunctionView: Equatable, Sendable, Codable {
    public var name: String
    public var path: String
    public var text: String?
    public var load: FunctionLoad?

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: WireKey.self)
        try c.put(name, "name"); try c.put(path, "path"); try c.some(text, "text"); try c.some(load, "load")
    }
}

public struct FunctionLoad: Equatable, Sendable, Codable {
    public var kind: String
    public var model: String?
    public var context: UInt32?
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
    /// A flow of a plane asks for a card.
    case flow(FlowNotice)
    /// A card of the daemon's about the session, in the client's language:
    /// two sessions that push each other out of the engine (AGL-168).
    case notice(String)

    public init(from decoder: Decoder) throws {
        let v = try Outside(from: decoder)
        switch v.tag {
        case "report": self = .report(try v.value())
        case "line": self = .line(try v.value())
        case "context": self = .context(try v.value())
        case "stored": self = .stored(try v.value())
        case "over": self = .over
        case "flow": self = .flow(try v.value())
        case "notice": self = .notice(try v.value())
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
        case let .flow(notice): try encoder.newtype("flow", notice)
        case let .notice(text): try encoder.newtype("notice", text)
        }
    }
}

/// One card of a flow.
public struct FlowNotice: Equatable, Sendable, Codable {
    public var plane: String
    public var flow: String
    public var state: String
    public var from: String?
    public var text: String?
    public var critical: Bool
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
    /// The run's inbox holds this many messages.
    case inbox(Int)
    /// The auto continue waits this many seconds; 0 takes it away.
    case auto(UInt32)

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
        case "inbox": self = .inbox(try v.value())
        case "auto": self = .auto(try v.value())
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
        case let .inbox(count): try encoder.newtype("inbox", count)
        case let .auto(seconds): try encoder.newtype("auto", seconds)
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
    /// A REPL ended by a lost terminal.
    case end(EndReason)
    case memory(name: String, kind: MemoryKind, text: String?)
    case media(Media)
    case compact(summary: String, question: String?)
    case command(CommandRecord)
    /// A line of the system: the server's, or the daemon's about the
    /// session (AGL-168).
    case system(text: String, failed: Bool)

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
        case "end": self = .end(try v.value())
        case "memory":
            let f = try v.fields()
            self = .memory(name: try f.get("name"), kind: try f.get("kind"), text: try f.opt("text"))
        case "media": self = .media(try v.value())
        case "compact":
            let f = try v.fields()
            self = .compact(summary: try f.get("summary"), question: try f.opt("question"))
        case "command": self = .command(try v.value())
        case "system":
            let f = try v.fields()
            self = .system(text: try f.get("text"), failed: try f.get("failed"))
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
                try $0.opt(text, "text"); try $0.put(call, "call"); try $0.some(summary, "summary")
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
        case let .end(reason): try encoder.newtype("end", reason)
        case let .memory(name, kind, text):
            try encoder.fields("memory") {
                try $0.put(name, "name"); try $0.put(kind, "kind"); try $0.opt(text, "text")
            }
        case let .media(media): try encoder.newtype("media", media)
        case let .compact(summary, question):
            try encoder.fields("compact") { try $0.put(summary, "summary"); try $0.opt(question, "question") }
        case let .command(line): try encoder.newtype("command", line)
        case let .system(text, failed):
            try encoder.fields("system") { try $0.put(text, "text"); try $0.put(failed, "failed") }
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
