// The REPL's commands a device takes (AGL-173, D7), read from the message
// field as `agentlibre-chat`'s `slash.rs` reads them: `/think`, `/new`,
// `/rename`, `/compact`, `/remember`, `/memory`. Plain data: the app says
// the usage and the refusals in its own language (AGL-083, D23).

import Foundation

public enum Slash: Equatable, Sendable {
    /// Not a command: a message.
    case message(String)
    /// A request to send, whose end comes as a `done`.
    case request(Request)
    /// `/think <level>`: the reasoning level of the messages from now on.
    case think(String)
    /// `/think` alone: the level is shown.
    case showThink
    /// `/memory remove <name>`, to be agreed first.
    case confirmRemove(name: String)
    /// A command the device does not take: `/function`, `/plane`, …
    case notHere(String)
    /// No such command.
    case unknown(String)
    /// A command whose words are wrong: its usage is shown.
    case usage(Command)
    /// A command that waits for the turn to end.
    case busy

    public enum Command: String, Equatable, Sendable {
        case think, rename, remember, memory
    }

    /// The reasoning levels, as the human sets them.
    public static let levels = ["off", "low", "medium", "xhigh"]

    /// The commands the device takes, for the app's menu.
    public static let commands = ["/new", "/rename", "/compact", "/think", "/remember", "/memory"]

    /// The REPL's commands the device does not take.
    static let elsewhere: Set<String> = ["/function", "/plane", "/attach", "/status", "/help", "/quit", "/exit"]

    /// `text` as the REPL reads it, for `session`; `reasoning`, the level
    /// of the messages; `busy`, whether a turn runs.
    public static func parse(_ text: String, session: String, reasoning: String?, busy: Bool) -> Slash {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard text.hasPrefix("/") else { return .message(text) }
        let (name, rest): (String, String) = {
            guard let space = text.firstIndex(where: \.isWhitespace) else { return (text, "") }
            return (String(text[..<space]), text[space...].trimmingCharacters(in: .whitespaces))
        }()
        if elsewhere.contains(name) { return .notHere(name) }
        if name == "/think" {
            guard let level = rest.split(whereSeparator: \.isWhitespace).first.map(String.init) else {
                return .showThink
            }
            return levels.contains(level) ? .think(level) : .usage(.think)
        }
        guard ["/new", "/rename", "/compact", "/remember", "/memory"].contains(name) else { return .unknown(name) }
        if busy { return .busy }
        switch name {
        case "/new":
            return .request(.new(session: session))
        case "/compact":
            return .request(.compact(session: session, reasoning: reasoning))
        case "/rename":
            return rest.isEmpty ? .usage(.rename) : .request(.rename(session: session, name: rest))
        case "/remember":
            return remember(rest, session: session, reasoning: reasoning)
        default:
            return memory(rest, session: session)
        }
    }

    /// `/remember [--workspace] name | text`; without `|`, a message that
    /// asks the model to remember (`words::parse_remember`).
    static func remember(_ rest: String, session: String, reasoning: String?) -> Slash {
        var rest = rest
        var workspace = false
        if rest.hasPrefix("--workspace") {
            let after = rest.dropFirst("--workspace".count)
            if after.isEmpty || after.first!.isWhitespace {
                workspace = true
                rest = after.trimmingCharacters(in: .whitespaces)
            }
        }
        guard !rest.isEmpty else { return .usage(.remember) }
        guard let bar = rest.firstIndex(of: "|") else {
            let message = workspace ? "remember, in the workspace's memory: \(rest)" : "remember: \(rest)"
            return .request(.say(session: session, message: message, attached: [], reasoning: reasoning))
        }
        let name = rest[..<bar].trimmingCharacters(in: .whitespaces)
        let text = rest[rest.index(after: bar)...].trimmingCharacters(in: .whitespaces)
        guard !name.isEmpty, !text.isEmpty else { return .usage(.remember) }
        return .request(.remember(session: session, name: name, text: text, workspace: workspace))
    }

    /// `/memory list`, `/memory show <name>`, `/memory remove <name> [--yes]`.
    static func memory(_ rest: String, session: String) -> Slash {
        let words = rest.split(whereSeparator: \.isWhitespace).map(String.init)
        switch words.first {
        case "list" where words.count == 1:
            return .request(.look(session: session, look: .list))
        case "show" where words.count == 2:
            return .request(.look(session: session, look: .show(name: words[1])))
        case "remove":
            let others = words.dropFirst()
            let yes = others.filter { $0 == "--yes" }
            let names = others.filter { $0 != "--yes" }
            guard yes.count <= 1, names.count == 1, !names[0].hasPrefix("-") else { return .usage(.memory) }
            return yes.isEmpty ? .confirmRemove(name: names[0]) : .request(.remove(session: session, name: names[0]))
        default:
            return .usage(.memory)
        }
    }
}
