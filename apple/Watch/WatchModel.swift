// The watch's state and its link to the iPhone (AGL-083, D3, D24, D25;
// AGL-173, D9): the session chosen among the ones held, the voice to it,
// stop, a plane's yes/no question.

import Foundation
import Observation
import WatchConnectivity

@MainActor
@Observable
final class WatchModel: NSObject {
    private(set) var state = WatchState()
    private(set) var recording = false
    /// A voice is on its way to the iPhone, its state not yet back.
    private(set) var sending = false
    private(set) var refreshing = false
    /// A plane's yes/no question waiting for the human.
    var question: WatchQuestion?
    /// The session the voice goes to; `nil`, the one last opened on the
    /// iPhone.
    private(set) var target: String? = UserDefaults.standard.string(forKey: "target") {
        didSet { UserDefaults.standard.set(target, forKey: "target") }
    }

    @ObservationIgnored private let recorder = Recorder()

    override init() {
        super.init()
        if WCSession.isSupported() {
            WCSession.default.delegate = self
            WCSession.default.activate()
        }
    }

    /// The session chosen; its state asked of the iPhone.
    func choose(_ session: WatchSession) {
        target = session.id
        state.session = session.title
        state.message = nil
        state.answer = nil
        refresh()
    }

    func toggleRecording() {
        if recording {
            recording = false
            guard let url = recorder.stop() else { return }
            send(url)
        } else {
            Task {
                do {
                    try await recorder.start()
                    recording = true
                } catch Recorder.Failure.denied {
                    state.error = String(localized: "agl may not use the microphone.")
                } catch {
                    state.error = error.localizedDescription
                }
            }
        }
    }

    /// The voice to the iPhone, which says it at once (D24); a message
    /// wakes its app to take the file.
    private func send(_ url: URL) {
        let session = WCSession.default
        guard session.activationState == .activated else {
            try? FileManager.default.removeItem(at: url)
            state.error = String(localized: "The iPhone cannot be reached.")
            return
        }
        var metadata: [String: Any] = [Link.kind: Link.Kind.voice.rawValue]
        metadata[Link.session] = target
        session.transferFile(url, metadata: metadata)
        sending = true
        state.error = nil
        state.message = nil
        state.answer = nil
        if session.isReachable {
            session.sendMessage([Link.kind: Link.Kind.wake.rawValue], replyHandler: { _ in }, errorHandler: nil)
        }
    }

    /// The session's state, asked of the iPhone (D25).
    func refresh() {
        ask(Link.Kind.refresh, busy: \.refreshing)
    }

    /// The running turn stopped (AGL-173, D9).
    func stop() {
        ask(Link.Kind.stop, busy: \.refreshing)
    }

    /// The answer to the plane's question.
    func answer(_ yes: Bool) {
        guard let question else { return }
        self.question = nil
        let session = WCSession.default
        guard session.activationState == .activated, session.isReachable else {
            state.error = String(localized: "The iPhone cannot be reached.")
            return
        }
        session.sendMessage([Link.kind: Link.Kind.answer.rawValue, Link.question: question.id,
                             Link.answer: yes ? "yes" : "no"],
                            replyHandler: { _ in }, errorHandler: { error in
            Task { @MainActor in self.state.error = error.localizedDescription }
        })
    }

    private func ask(_ kind: Link.Kind, busy: ReferenceWritableKeyPath<WatchModel, Bool>) {
        let session = WCSession.default
        guard session.activationState == .activated, !self[keyPath: busy] else { return }
        guard session.isReachable else {
            if state.answer == nil {
                state.error = String(localized: "The iPhone cannot be reached.")
            }
            return
        }
        self[keyPath: busy] = true
        var message: [String: Any] = [Link.kind: kind.rawValue]
        message[Link.session] = target
        session.sendMessage(message, replyHandler: { reply in
            Task { @MainActor in
                self[keyPath: busy] = false
                self.take(reply)
            }
        }, errorHandler: { error in
            Task { @MainActor in
                self[keyPath: busy] = false
                self.state.error = error.localizedDescription
            }
        })
    }

    private func take(_ dictionary: [String: Any]) {
        guard dictionary[Link.kind] as? String == Link.Kind.state.rawValue else { return }
        let new = WatchState(dictionary)
        if let question = new.question { self.question = question }
        // A question alone says nothing of the session.
        if new.question != nil, new.sessionID == nil, new.error == nil { return }
        sending = false
        if !new.sessions.isEmpty { state.sessions = new.sessions }
        // An error keeps what was shown before it.
        if new.error != nil {
            state.error = new.error
            state.busy = false
        } else {
            let sessions = state.sessions
            state = new
            state.sessions = sessions
        }
    }
}

extension WatchModel: WCSessionDelegate {
    nonisolated func session(_ session: WCSession, activationDidCompleteWith state: WCSessionActivationState,
                             error: Error?) {
        guard state == .activated else { return }
        Task { @MainActor in self.refresh() }
    }

    nonisolated func session(_ session: WCSession, didReceiveMessage message: [String: Any]) {
        Task { @MainActor in self.take(message) }
    }

    nonisolated func session(_ session: WCSession, didReceiveUserInfo userInfo: [String: Any] = [:]) {
        Task { @MainActor in self.take(userInfo) }
    }

    nonisolated func session(_ session: WCSession, didFinish fileTransfer: WCSessionFileTransfer, error: Error?) {
        let url = fileTransfer.file.fileURL
        Task { @MainActor in
            // Sent or not, the recording is gone.
            try? FileManager.default.removeItem(at: url)
            if let error {
                self.sending = false
                self.state.error = error.localizedDescription
            }
        }
    }
}
