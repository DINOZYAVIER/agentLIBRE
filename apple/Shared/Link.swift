// What the watch and the iPhone say to each other over WatchConnectivity
// (AGL-083, D3, D24, D25). The watch holds no token: the iPhone speaks to
// the bridge for it.
//
// watch → iPhone:
//   a file, metadata `kind: voice`: a recorded voice, m4a; the iPhone
//     transcribes it and says it to the session last opened on it (D24);
//   a message `kind: wake`: wakes the iPhone's app, so that the file is
//     taken at once;
//   a message `kind: refresh`, with a reply: the state of that session (D25).
// iPhone → watch:
//   a message or user info `kind: state`: the state, as below.

import Foundation

enum Link {
    static let kind = "kind"

    enum Kind: String {
        case voice, wake, refresh, state
    }

    /// The session's name, or its id.
    static let session = "session"
    /// The last message said to the session.
    static let message = "message"
    /// The last answer to it.
    static let answer = "answer"
    /// Whether the session's turn still runs.
    static let busy = "busy"
    /// What went wrong, in the app's language.
    static let error = "error"
}

/// The state of the session the watch speaks to.
struct WatchState: Equatable {
    var session: String?
    var message: String?
    var answer: String?
    var busy = false
    var error: String?

    init(session: String? = nil, message: String? = nil, answer: String? = nil, busy: Bool = false,
         error: String? = nil) {
        self.session = session
        self.message = message
        self.answer = answer
        self.busy = busy
        self.error = error
    }

    init(_ dictionary: [String: Any]) {
        session = dictionary[Link.session] as? String
        message = dictionary[Link.message] as? String
        answer = dictionary[Link.answer] as? String
        busy = dictionary[Link.busy] as? Bool ?? false
        error = dictionary[Link.error] as? String
    }

    var dictionary: [String: Any] {
        var dictionary: [String: Any] = [Link.kind: Link.Kind.state.rawValue, Link.busy: busy]
        dictionary[Link.session] = session
        dictionary[Link.message] = message
        dictionary[Link.answer] = answer
        dictionary[Link.error] = error
        return dictionary
    }
}
