// The conversation as the apps show it (AGL-083, D14): the rows a session's
// past, reports and ends make, as `agentlibre-chat`'s model makes them.
// Plain data: the app draws it, in its own language (D23).

import Foundation

public struct Conversation: Equatable, Sendable {
    public enum Who: Equatable, Sendable {
        /// The human's message.
        case you
        /// The agent's text: its answer, or what it wrote before a call.
        case agent
        /// The calls between two of the agent's texts, folded.
        case steps
        /// A stop, a cut-off, an error.
        case note(Note)
    }

    public enum Note: Equatable, Sendable {
        /// The human stopped the turn.
        case stopped
        /// The turn stopped for `reason`; `why`, in the Function's words.
        case stoppedFor(StopReason, why: String?)
        /// A generation was cut off at its token budget.
        case cutOff
        /// An error, a refusal: in the client's language already.
        case error(String)
        /// A flow's wake delivered to this session (AGL-121, D55): who
        /// woke it, and the line.
        case wake(flow: String, text: String)
        /// A line of the system: the server's, or the daemon's about the
        /// session, as two sessions pushing each other out of the engine
        /// (AGL-168; AGL-173, D8).
        case system(String, failed: Bool)
        /// The human's message entered the running turn at its next step
        /// (AGL-141; AGL-173, D8).
        case entered
        /// The context was compacted.
        case compacted
        /// A command of the session, as `/rename` or `/memory`, and what it
        /// said (AGL-173, D7).
        case command(String, output: String?, failed: Bool)
        /// A line a command said.
        case told(String, failed: Bool)
    }

    public struct Row: Equatable, Sendable, Identifiable {
        public let id: Int
        public var who: Who
        public var text: String
        public var steps: [Step]
    }

    /// A call of the agent's: its line, and its output once it came.
    public struct Step: Equatable, Sendable, Identifiable {
        public let id: String
        /// The tool and the summary the wire carries (AGL-121, D52).
        public var tool: String
        public var argument: String
        /// The output's first lines, and whether the call failed.
        public var output: String?
        public var failed: Bool
    }

    public private(set) var rows: [Row] = []
    /// The row the arriving text goes to.
    private var streaming: Int?
    private var next = 0

    /// The most of a tool's argument its line shows.
    static let argumentChars = 80
    /// The most lines of an output a step shows.
    static let outputLines = 20

    public init() {}

    /// A session's past: its messages, answers, calls and stops; and what
    /// its running turn is writing, which the arriving text goes on from.
    public init(history events: [Event], writing: Writing = Writing()) {
        for event in events {
            switch event {
            case let .user(text): push(.you, text)
            case let .wake(flow, text): push(.note(.wake(flow: flow, text: text)), "")
            case let .answer(text): push(.agent, text)
            case let .call(text, call, summary):
                if let text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    push(.agent, text)
                }
                self.call(call, summary)
            case let .stop(reason) where reason != .interrupted:
                push(.note(.stoppedFor(reason, why: nil)), "")
            case .cutOff: push(.note(.cutOff), "")
            case let .result(id, outcome, content): result(id, outcome, content)
            case let .system(text, failed): push(.note(.system(text, failed: failed)), "")
            case .compact: push(.note(.compacted), "")
            case let .command(line): push(.note(.command(line.line, output: line.output, failed: line.failed)), "")
            default: break
            }
        }
        if !writing.text.isEmpty {
            push(.agent, writing.text)
            streaming = rows.count - 1
        }
    }

    /// The last answer, and the message it answers.
    public var last: (message: String?, answer: String?) {
        let message = rows.last { $0.who == .you }?.text
        let lastYou = rows.lastIndex { $0.who == .you } ?? -1
        let answer = rows.indices.last { $0 > lastYou && rows[$0].who == .agent }.map { rows[$0].text }
        return (message, answer)
    }

    /// The human's message, shown as it is sent.
    public mutating func said(_ text: String) {
        streaming = nil
        push(.you, text)
    }

    /// A line of the app's own: a refusal, an error.
    public mutating func note(_ note: Note) {
        streaming = nil
        push(.note(note), "")
    }

    /// What the session's plane sent.
    public mutating func sent(_ sent: Sent) {
        guard case let .report(report) = sent else { return }
        switch report {
        case let .actionText(piece):
            let at: Int
            if let streaming {
                at = streaming
            } else {
                push(.agent, "")
                at = rows.count - 1
                streaming = at
            }
            rows[at].text += piece
        case let .event(.call(text, call, summary)):
            // What was written before the call is its text.
            let at = streaming
            streaming = nil
            if let at {
                if let text {
                    rows[at].text = text
                } else if rows[at].text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    rows.remove(at: at)
                }
            } else if let text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                push(.agent, text)
            }
            self.call(call, summary)
        case let .event(.answer(text)):
            if let at = streaming {
                rows[at].text = text
                streaming = nil
            } else {
                push(.agent, text)
            }
        case .event(.cutOff):
            note(.cutOff)
        case let .event(.result(id, outcome, content)):
            result(id, outcome, content)
        case let .event(.system(text, failed)):
            note(.system(text, failed: failed))
        case .event(.wake(let flow, let text)):
            note(.wake(flow: flow, text: text))
        case .event(.compact):
            note(.compacted)
        case let .transition(transition) where transition.event == .stepStart:
            // A new step's text is a row of its own.
            streaming = nil
        default:
            break
        }
    }

    /// A command's end: a turn's stop or error.
    public mutating func done(_ done: Done) {
        streaming = nil
        switch done.turn {
        case .ok(.stopped(.interrupted)): note(.stopped)
        case let .ok(.stopped(reason)): note(.stoppedFor(reason, why: done.why))
        case let .err(error): note(.error(error))
        default: break
        }
        switch done.said {
        case let .err(error): note(.error(error))
        case let .ok(said):
            for line in said.lines {
                switch line {
                case let .output(text), let .notice(text), let .pending(text): note(.told(text, failed: false))
                case let .refusal(text), let .fault(text): note(.told(text, failed: true))
                }
            }
            if let content = said.content, !content.isEmpty { note(.told(content, failed: said.failed)) }
            if let error = said.recordError { note(.error(error)) }
        case nil: break
        }
    }

    private mutating func push(_ who: Who, _ text: String) {
        rows.append(Row(id: next, who: who, text: text, steps: []))
        next += 1
    }

    /// A call: a step of the last row of steps, or of a new one after the
    /// agent's text.
    private mutating func call(_ call: ToolCall, _ summary: String?) {
        if rows.last?.who != .steps { push(.steps, "") }
        rows[rows.count - 1].steps.append(Step(
            id: call.id, tool: call.name, argument: Conversation.cut(summary ?? ""),
            output: nil, failed: false))
    }

    /// A call's output, on its step.
    private mutating func result(_ id: String, _ outcome: Outcome, _ content: String) {
        for r in rows.indices.reversed() where rows[r].who == .steps {
            if let s = rows[r].steps.firstIndex(where: { $0.id == id }) {
                rows[r].steps[s].output = Conversation.output(content)
                rows[r].steps[s].failed = outcome != .ok
                return
            }
        }
    }

    /// A summary, trimmed and cut to `argumentChars`.
    static func cut(_ text: String) -> String {
        let first = text.trimmingCharacters(in: .whitespaces)
        guard first.count > argumentChars else { return first }
        return String(first.prefix(argumentChars - 1)).trimmingCharacters(in: .whitespaces) + "…"
    }

    /// An output's first `outputLines`; the count of the others is the
    /// app's to say.
    static func output(_ content: String) -> String {
        let lines = content.split(separator: "\n", omittingEmptySubsequences: false)
        if lines.count <= outputLines {
            return String(content.reversed().drop { $0.isWhitespace || $0.isNewline }.reversed())
        }
        return lines.prefix(outputLines).joined(separator: "\n") + "\n…"
    }
}
