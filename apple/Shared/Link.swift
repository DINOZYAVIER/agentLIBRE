// What the watch and the iPhone say to each other over WatchConnectivity
// (AGL-083, D3, D24, D25; AGL-173, D9). The watch holds no token: the iPhone
// speaks to the bridge for it.
//
// watch → iPhone:
//   a file, metadata `kind: voice` and `session`: a recorded voice, m4a; the
//     iPhone transcribes it and says it to that session, or to the one last
//     opened on it with no `session` (D24);
//   a message `kind: wake`: wakes the iPhone's app, so that the file is
//     taken at once;
//   a message `kind: refresh`, `session`, with a reply: the state (D25);
//   a message `kind: stop`, `session`, with a reply: the turn stopped, and
//     the state (AGL-173 D9);
//   a message `kind: answer`, `question`, `answer`: the answer to a plane's
//     yes/no question (AGL-173 D9).
// iPhone → watch:
//   a message or user info `kind: state`: the state, as below.

import Foundation

enum Link {
    static let kind = "kind"

    enum Kind: String {
        case voice, wake, refresh, stop, answer, state
    }

    /// The id of the session the watch speaks to; in the state, its name.
    static let session = "session"
    static let sessionID = "sessionID"
    /// The last message said to the session.
    static let message = "message"
    /// The last answer to it.
    static let answer = "answer"
    /// Whether the session's turn still runs.
    static let busy = "busy"
    /// What went wrong, in the app's language.
    static let error = "error"
    /// The sessions the daemon holds: `id`, `title`, `busy`.
    static let sessions = "sessions"
    /// A plane's yes/no question: its id, as a string, and its text.
    static let question = "question"
    static let questionText = "questionText"
}

/// A session the watch can speak to.
struct WatchSession: Equatable, Identifiable {
    var id: String
    var title: String
    var busy: Bool

    init(id: String, title: String, busy: Bool) {
        self.id = id
        self.title = title
        self.busy = busy
    }

    init?(_ dictionary: [String: Any]) {
        guard let id = dictionary["id"] as? String else { return nil }
        self.id = id
        title = dictionary["title"] as? String ?? id
        busy = dictionary["busy"] as? Bool ?? false
    }

    var dictionary: [String: Any] { ["id": id, "title": title, "busy": busy] }
}

/// A plane's yes/no question, on the watch.
struct WatchQuestion: Equatable, Identifiable {
    var id: String
    var text: String
}

/// The state of the session the watch speaks to.
struct WatchState: Equatable {
    var session: String?
    var sessionID: String?
    var message: String?
    var answer: String?
    var busy = false
    var error: String?
    var sessions: [WatchSession] = []
    var question: WatchQuestion?

    init(session: String? = nil, sessionID: String? = nil, message: String? = nil, answer: String? = nil,
         busy: Bool = false, error: String? = nil, sessions: [WatchSession] = [], question: WatchQuestion? = nil) {
        self.session = session
        self.sessionID = sessionID
        self.message = message
        self.answer = answer
        self.busy = busy
        self.error = error
        self.sessions = sessions
        self.question = question
    }

    init(_ dictionary: [String: Any]) {
        session = dictionary[Link.session] as? String
        sessionID = dictionary[Link.sessionID] as? String
        message = dictionary[Link.message] as? String
        answer = dictionary[Link.answer] as? String
        busy = dictionary[Link.busy] as? Bool ?? false
        error = dictionary[Link.error] as? String
        sessions = (dictionary[Link.sessions] as? [[String: Any]] ?? []).compactMap(WatchSession.init)
        if let id = dictionary[Link.question] as? String, let text = dictionary[Link.questionText] as? String {
            question = WatchQuestion(id: id, text: text)
        }
    }

    var dictionary: [String: Any] {
        var dictionary: [String: Any] = [Link.kind: Link.Kind.state.rawValue, Link.busy: busy]
        dictionary[Link.session] = session
        dictionary[Link.sessionID] = sessionID
        dictionary[Link.message] = message
        dictionary[Link.answer] = answer
        dictionary[Link.error] = error
        if !sessions.isEmpty { dictionary[Link.sessions] = sessions.map(\.dictionary) }
        dictionary[Link.question] = question?.id
        dictionary[Link.questionText] = question?.text
        return dictionary
    }
}
