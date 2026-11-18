// The iOS app's state (AGL-083, D14): the pairing, the bridge, the
// sessions, the session open and its conversation. The connection lives
// while the app is in the foreground; iOS ends it in the background, and
// the conversation is read again by `history` when the app comes back (D13).

import AglKit
import Foundation
import Observation

@MainActor
@Observable
final class AppModel {
    enum Status: Equatable {
        case offline
        case connecting
        case online
        case failed(String)
    }

    /// A plane's question to this client.
    struct Question: Identifiable, Equatable {
        let id: UInt64
        let ask: Ask
        let text: String
    }

    private(set) var pairing: Pairing? = Keychain.load()
    private(set) var status: Status = .offline
    private(set) var sessions: [SessionInfo] = []
    /// The session open, and how `open` answered.
    private(set) var session: LastSession?
    private(set) var conversation = Conversation()
    private(set) var busy = false
    var question: Question?
    var draft = ""
    private(set) var recording = false
    private(set) var transcribing = false
    /// A failure to show, outside the conversation.
    var alert: String?

    @ObservationIgnored private var bridge: Bridge?
    @ObservationIgnored private var listening: Task<Void, Never>?
    @ObservationIgnored private let recorder = Recorder()

    // MARK: Pairing

    func pair(_ code: String) -> Bool {
        guard let pairing = try? Pairing.parse(code) else { return false }
        do {
            try Keychain.save(pairing)
        } catch {
            alert = error.text
            return false
        }
        self.pairing = pairing
        Task { await resume() }
        return true
    }

    func unpair() {
        suspend()
        Keychain.remove()
        pairing = nil
        sessions = []
        session = nil
        conversation = Conversation()
    }

    // MARK: The connection

    /// In the foreground: connected, the sessions listed, the session
    /// open opened again and its past read.
    func resume() async {
        guard pairing != nil, bridge == nil else { return }
        guard await connect() != nil else { return }
        await refresh()
        if let session { await open(session) }
    }

    /// In the background: the connection closed.
    func suspend() {
        listening?.cancel()
        listening = nil
        bridge?.close()
        bridge = nil
        if recording { recorder.cancel(); recording = false }
        status = .offline
    }

    private func connect() async -> Bridge? {
        if let bridge { return bridge }
        // One connection at a time.
        guard let pairing, status != .connecting else { return nil }
        status = .connecting
        let bridge = Bridge(pairing: pairing)
        do {
            try await bridge.connect(lang: daemonLang)
        } catch {
            bridge.close()
            status = .failed(error.text)
            return nil
        }
        self.bridge = bridge
        status = .online
        listening = Task { [weak self] in
            for await reply in bridge.events {
                self?.handle(reply)
            }
            self?.lost(bridge)
        }
        return bridge
    }

    /// The connection ended under the app.
    private func lost(_ bridge: Bridge) {
        guard self.bridge === bridge else { return }
        self.bridge = nil
        listening = nil
        busy = false
        status = .failed(bridge.ending?.text ?? BridgeError.notConnected.text)
    }

    /// `request`'s reply; a failure is shown and gives `nil`.
    private func call(_ request: Request) async -> Reply? {
        // A connection lost: made again, and the session opened again, so
        // that its reports come.
        if bridge == nil { await resume() }
        guard let bridge else { return nil }
        do {
            return try await bridge.call(request)
        } catch BridgeError.refused(let error) {
            if session != nil { conversation.note(.error(error)) } else { alert = error }
        } catch {
            alert = error.text
        }
        return nil
    }

    // MARK: Sessions

    func refresh() async {
        if case let .sessions(sessions)? = await call(.sessions) {
            self.sessions = sessions
        }
    }

    func open(_ info: SessionInfo) async {
        let session = LastSession(info)
        await open(session)
        busy = info.busy
    }

    private func open(_ session: LastSession) async {
        guard case let .opened(opened)? = await call(.open(session.open)) else { return }
        var session = session
        session.id = opened.session.id
        session.title = opened.session.name ?? session.title
        self.session = session
        session.save()
        if case let .history(_, events)? = await call(.history(session: session.id)) {
            conversation = Conversation(history: events)
        }
        if let info = sessions.first(where: { $0.id == session.id }) { busy = info.busy }
    }

    /// The session left: the app no longer holds it.
    func leave() async {
        guard let session else { return }
        self.session = nil
        conversation = Conversation()
        busy = false
        question = nil
        _ = await call(.close(session: session.id))
    }

    // MARK: A turn

    func send() async {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let session, !text.isEmpty else { return }
        guard case .ok? = await call(.say(session: session.id, message: text, attached: [], reasoning: nil)) else {
            return
        }
        conversation.said(text)
        draft = ""
        busy = true
    }

    func stop() async {
        guard let session, let bridge else { return }
        try? await bridge.notify(.stop(session: session.id))
    }

    func answer(_ text: String?) async {
        guard let question, let bridge else { return }
        self.question = nil
        try? await bridge.notify(.answer(question: question.id, answer: text))
    }

    // MARK: Voice

    /// Recording starts; the second time, it stops and its text is added
    /// to the draft, to be read and edited before it is sent (D14).
    func toggleRecording() async {
        if recording {
            recording = false
            guard let url = recorder.stop() else { return }
            defer { try? FileManager.default.removeItem(at: url) }
            guard let data = try? Data(contentsOf: url), let session else { return }
            transcribing = true
            defer { transcribing = false }
            let audio = Attached.audio(data, name: "voice.m4a", ext: "m4a")
            if case let .transcribed(text)? = await call(.transcribe(dir: session.workspace, plane: session.plane,
                                                                      audio: audio)) {
                let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
                draft = draft.isEmpty ? text : draft + " " + text
            }
        } else {
            do {
                try await recorder.start()
                recording = true
            } catch Recorder.Failure.denied {
                alert = String(localized: "agl may not use the microphone: allow it in Settings.")
            } catch {
                alert = error.text
            }
        }
    }

    // MARK: What the daemon sends

    private func handle(_ reply: Reply) {
        switch reply {
        case let .sent(of, sent) where of == session?.id:
            if case let .report(.transition(transition)) = sent {
                busy = transition.to != .ready
            }
            conversation.sent(sent)
        case let .done(of, done, _) where of == session?.id:
            if done.turn != nil { busy = false }
            conversation.done(done)
        case let .question(id, _, ask, text):
            question = Question(id: id, ask: ask, text: text)
        default:
            break
        }
    }
}
