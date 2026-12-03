// The iOS app's state (AGL-083, D14; AGL-173, D7, D8): the pairing, the
// bridge, the sessions held and past, the session open and its
// conversation, the REPL's commands of a session. The connection lives
// while the app is in the foreground; iOS ends it in the background, and
// the conversation is read again by `history` when the app comes back
// (AGL-083 D13); the turn goes on without the app (AGL-125; AGL-173 D10).

import AglKit
import Foundation
import Observation
import UIKit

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

    /// A message held back while other sessions run (AGL-173, D8).
    struct Warning: Identifiable, Equatable {
        let id = UUID()
        /// The other sessions that run, by name.
        let others: [String]
    }

    private(set) var pairing: Pairing? = Keychain.load()
    private(set) var status: Status = .offline
    private(set) var sessions: [SessionInfo] = []
    /// The past sessions the daemon does not hold, the newest first.
    private(set) var past: [PastSession] = []
    /// The session open, and how `open` answered.
    private(set) var session: LastSession?
    private(set) var opened: Opened?
    private(set) var conversation = Conversation()
    private(set) var busy = false
    /// The phase of the running turn, for the status row.
    private(set) var phase: Phase?
    /// The context the last step used, and the server's.
    private(set) var contextUsed: Int?
    private(set) var contextTotal: Int?
    /// The reasoning level of the messages; `nil`, the Function's.
    private(set) var reasoning: String?
    /// The messages that wait in the run's inbox, as `queue` lists them;
    /// `inboxCount`, as the turn tells it.
    private(set) var inbox: [InboxMessage] = []
    private(set) var inboxCount = 0
    var showingInbox = false
    /// The photos of the next message, their placeholders in the draft.
    private(set) var attachments: [Attached] = []
    var question: Question?
    var warning: Warning?
    /// `/memory remove <name>`, waiting to be agreed.
    var removing: String?
    var draft = ""
    private(set) var recording = false
    private(set) var transcribing = false
    /// A voice goes as the message at once, or into the draft to be read
    /// first (AGL-123; AGL-173 D7). At once is the REPL's default.
    var voiceSendsAtOnce: Bool = UserDefaults.standard.object(forKey: "voiceSendsAtOnce") as? Bool ?? true {
        didSet { UserDefaults.standard.set(voiceSendsAtOnce, forKey: "voiceSendsAtOnce") }
    }
    /// A failure to show, outside the conversation.
    var alert: String?

    @ObservationIgnored private var bridge: Bridge?
    @ObservationIgnored private var listening: Task<Void, Never>?
    @ObservationIgnored private let recorder = Recorder()
    /// The session's media of each kind: image, video, audio.
    @ObservationIgnored private var media: [UInt32] = [0, 0, 0]

    init() {
        // A yes/no question answered on the watch (AGL-173, D9).
        WatchLink.shared.answered = { [weak self] id, answer in
            guard let self, self.question?.id == id else { return }
            Task { await self.answer(answer) }
        }
    }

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
        past = []
        forget()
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
        phase = nil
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

    /// The sessions held, and the past ones.
    func refresh() async {
        if case let .sessions(sessions)? = await call(.sessions) {
            self.sessions = sessions
        }
        if case let .past(past)? = await call(.past(dir: nil, plane: nil, limit: 30)) {
            let held = Set(sessions.map(\.id))
            self.past = past.filter { !held.contains($0.id) }
        }
    }

    func open(_ info: SessionInfo) async {
        await open(LastSession(info))
        if session?.id == info.id { busy = info.busy }
    }

    func open(_ past: PastSession) async {
        await open(LastSession(past))
    }

    private func open(_ session: LastSession) async {
        guard case let .opened(opened)? = await call(.open(session.open)) else { return }
        var session = session
        session.id = opened.session.id
        session.title = opened.session.name ?? session.title
        self.session = session
        session.save()
        self.opened = opened
        reasoning = opened.reasoning
        contextTotal = opened.context
        contextUsed = nil
        media = opened.session.media
        attachments = []
        inboxCount = 0
        phase = nil
        if case let .history(_, events, _, writing)? = await call(.history(session: session.id)) {
            conversation = Conversation(history: events, writing: writing)
        }
        if let info = sessions.first(where: { $0.id == session.id }) { busy = info.busy }
    }

    /// The session left: the app no longer holds it.
    func leave() async {
        guard let session else { return }
        forget()
        _ = await call(.close(session: session.id))
        await refresh()
    }

    private func forget() {
        session = nil
        opened = nil
        conversation = Conversation()
        busy = false
        phase = nil
        question = nil
        attachments = []
        inbox = []
        inboxCount = 0
    }

    // MARK: A message, a command

    /// The draft: a message, or one of the REPL's commands (AGL-173, D7).
    /// `anyway`: sent though other sessions run (D8).
    func send(anyway: Bool = false) async {
        guard let session else { return }
        let text = draft
        switch Slash.parse(text, session: session.id, reasoning: reasoning, busy: busy) {
        case let .message(message):
            await say(message, anyway: anyway)
        case let .request(request):
            await command(text, request)
        case let .think(level):
            reasoning = level
            draft = ""
            conversation.note(.told(String(localized: "Reasoning: \(levelText(level))"), failed: false))
        case .showThink:
            draft = ""
            conversation.note(.told(String(localized: "Reasoning: \(levelText(reasoning))"), failed: false))
        case let .confirmRemove(name):
            removing = name
        case let .notHere(name):
            conversation.note(.error(String(localized: "\(name) is the terminal's, not the iPhone's.")))
        case let .unknown(name):
            conversation.note(.error(String(localized: "No command \(name).")))
        case let .usage(command):
            conversation.note(.error(usageText(command)))
        case .busy:
            conversation.note(.error(String(localized: "The command waits for the turn to end.")))
        }
    }

    private func say(_ message: String, anyway: Bool) async {
        guard let session, !message.isEmpty || !attachments.isEmpty else { return }
        // Another session that runs shares the engine: its cache and this
        // one's push each other out (AGL-168; AGL-173 D8).
        if !anyway {
            if case let .sessions(sessions)? = await call(.sessions) { self.sessions = sessions }
            let others = sessions.filter { $0.busy && $0.id != session.id }
            if !others.isEmpty {
                warning = Warning(others: others.map { $0.name ?? $0.id })
                return
            }
        }
        let request = Request.say(session: session.id, message: message, attached: attachments, reasoning: reasoning)
        guard case .ok? = await call(request) else { return }
        conversation.said(message)
        draft = ""
        attachments = []
        busy = true
    }

    private func command(_ line: String, _ request: Request) async {
        conversation.note(.command(line.trimmingCharacters(in: .whitespacesAndNewlines), output: nil, failed: false))
        guard case .ok? = await call(request) else { return }
        draft = ""
        if case .compact = request { busy = true }
        if case .say = request { busy = true }
    }

    /// A command of the menu, as if typed.
    func run(_ line: String) async {
        draft = line
        await send()
    }

    /// `/memory remove <name>`, agreed.
    func remove(_ name: String) async {
        removing = nil
        await run("/memory remove \(name) --yes")
    }

    func setReasoning(_ level: String?) {
        reasoning = level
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

    // MARK: The inbox

    func openInbox() async {
        guard let session else { return }
        if case let .inbox(_, entries)? = await call(.queue(session: session.id)) {
            inbox = entries
            showingInbox = true
        }
    }

    func unqueue(_ target: UnqueueTarget) async {
        guard let session else { return }
        if case let .inbox(_, entries)? = await call(.unqueue(session: session.id, target: target)) {
            inbox = entries
            inboxCount = entries.count
        }
    }

    // MARK: Photos

    /// A photo attached to the next message, its placeholder put into the
    /// draft, numbered after the session's images (AGL-014, D18).
    func attach(photo data: Data) {
        guard let image = UIImage(data: data), let jpeg = image.jpegData(compressionQuality: 0.85) else {
            alert = String(localized: "The photo cannot be read.")
            return
        }
        let number = media[0] + UInt32(attachments.count) + 1
        attachments.append(Attached(number: number, kind: .image, name: "photo-\(number).jpg", ext: "jpg",
                                    base64: jpeg.base64EncodedString()))
        let placeholder = "[Image#\(number)]"
        draft = draft.isEmpty ? placeholder + " " : draft + " " + placeholder + " "
    }

    func detach(_ attached: Attached) {
        attachments.removeAll { $0.number == attached.number }
        draft = draft.replacingOccurrences(of: "[Image#\(attached.number)] ", with: "")
            .replacingOccurrences(of: "[Image#\(attached.number)]", with: "")
    }

    // MARK: Voice

    /// Recording starts; the second time, it stops and its text is sent at
    /// once or added to the draft, by `voiceSendsAtOnce`.
    func toggleRecording() async {
        if recording {
            recording = false
            guard let url = recorder.stop() else { return }
            defer { try? FileManager.default.removeItem(at: url) }
            guard let data = try? Data(contentsOf: url), let session else { return }
            transcribing = true
            let audio = Attached.audio(data, name: "voice.m4a", ext: "m4a")
            let reply = await call(.transcribe(session: session.id, audio: audio, prompt: nil))
            transcribing = false
            guard case let .transcribed(text, _)? = reply else { return }
            let heard = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !heard.isEmpty else {
                conversation.note(.error(String(localized: "Nothing was heard.")))
                return
            }
            draft = draft.isEmpty ? heard : draft + " " + heard
            if voiceSendsAtOnce { await send() }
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
            switch sent {
            case let .report(.transition(transition)):
                busy = transition.to != .ready
                phase = busy ? transition.to : nil
            case let .report(.contextUsed(tokens)):
                contextUsed = tokens
            case let .report(.inbox(count)):
                inboxCount = count
            case let .context(tokens):
                contextTotal = tokens
            case let .stored(stored):
                media = stored
            default:
                break
            }
            conversation.sent(sent)
        case let .done(of, done, _) where of == session?.id:
            busy = false
            phase = nil
            if !done.session.id.isEmpty { media = done.session.media }
            // `/new` gives the session the app goes on with.
            if !done.session.id.isEmpty, var session, done.session.id != session.id {
                session.id = done.session.id
                session.title = done.session.name ?? done.session.id
                self.session = session
                session.save()
                conversation = Conversation()
                contextUsed = nil
                inboxCount = 0
            } else if let name = done.session.name, var session, session.title != name {
                session.title = name
                self.session = session
                session.save()
            }
            conversation.done(done)
        case let .entered(of) where of == session?.id:
            conversation.note(.entered)
        case let .question(id, _, ask, text):
            question = Question(id: id, ask: ask, text: text)
            if ask == .yes { WatchLink.ask(id, text, session: session?.title) }
        default:
            break
        }
    }
}

/// A reasoning level, in the app's language; `nil`, the Function's.
func levelText(_ level: String?) -> String {
    switch level {
    case nil: return String(localized: "the Function's")
    case "off": return String(localized: "off")
    case "low": return String(localized: "low")
    case "medium": return String(localized: "medium")
    case "xhigh": return String(localized: "xhigh")
    case let level?: return level
    }
}

/// A command's usage, in the app's language.
func usageText(_ command: Slash.Command) -> String {
    switch command {
    case .think: return String(localized: "Usage: /think off|low|medium|xhigh")
    case .rename: return String(localized: "Usage: /rename <name>")
    case .remember: return String(localized: "Usage: /remember [--workspace] <name> | <text>")
    case .memory: return String(localized: "Usage: /memory list | show <name> | remove <name>")
    }
}
