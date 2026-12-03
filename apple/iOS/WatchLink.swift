// The iPhone's side of the watch (AGL-083, D3, D24, D25; AGL-173, D9): the
// watch's voice said to the session it chose, or to the one last opened on
// the iPhone; that session's state and the sessions held when the watch
// asks; stop; a plane's yes/no question answered on the watch. A message
// from the watch wakes the app in the background, for a short time: each
// request is a connection of its own, closed when it is answered.

import AglKit
import Foundation
import UIKit
import WatchConnectivity

final class WatchLink: NSObject, WCSessionDelegate, @unchecked Sendable {
    static let shared = WatchLink()

    /// An answer from the watch to a question the app in the foreground
    /// holds.
    @MainActor var answered: ((UInt64, String?) -> Void)?
    /// The answer a request of the watch's waits for, in the background.
    @MainActor private var waiting: (id: UInt64, continuation: CheckedContinuation<String?, Never>)?

    /// How long a question waits for the watch's answer: within the time
    /// iOS gives an app in the background.
    private static let answerWait: Duration = .seconds(20)

    func activate() {
        guard WCSession.isSupported() else { return }
        WCSession.default.delegate = self
        WCSession.default.activate()
    }

    // MARK: WCSessionDelegate

    func session(_ session: WCSession, activationDidCompleteWith state: WCSessionActivationState, error: Error?) {}

    func sessionDidBecomeInactive(_ session: WCSession) {}

    func sessionDidDeactivate(_ session: WCSession) {
        // Another watch is paired: the new one's session.
        WCSession.default.activate()
    }

    func session(_ session: WCSession, didReceive file: WCSessionFile) {
        guard file.metadata?[Link.kind] as? String == Link.Kind.voice.rawValue,
              // The file is removed once this method returns.
              let data = try? Data(contentsOf: file.fileURL)
        else { return }
        let target = file.metadata?[Link.session] as? String
        Task { @MainActor in
            let state = await WatchLink.inBackground { await WatchLink.voice(data, to: target) }
            WatchLink.tell(state)
        }
    }

    func session(_ session: WCSession, didReceiveMessage message: [String: Any],
                 replyHandler: @escaping ([String: Any]) -> Void) {
        let target = message[Link.session] as? String
        switch message[Link.kind] as? String {
        case Link.Kind.refresh.rawValue:
            Task { @MainActor in
                let state = await WatchLink.inBackground { await WatchLink.state(of: target) }
                replyHandler(state.dictionary)
            }
        case Link.Kind.stop.rawValue:
            Task { @MainActor in
                let state = await WatchLink.inBackground { await WatchLink.stop(target) }
                replyHandler(state.dictionary)
            }
        case Link.Kind.answer.rawValue:
            let id = (message[Link.question] as? String).flatMap(UInt64.init)
            let answer = message[Link.answer] as? String
            Task { @MainActor in
                if let id { WatchLink.shared.take(id, answer) }
                replyHandler([:])
            }
        default:
            // `wake`: the app runs, the file comes.
            replyHandler([:])
        }
    }

    // MARK: Questions

    /// A yes/no question of the app in the foreground, shown on the watch
    /// too (AGL-173, D9).
    @MainActor
    static func ask(_ id: UInt64, _ text: String, session: String?) {
        tell(WatchState(session: session, question: WatchQuestion(id: String(id), text: text)))
    }

    @MainActor
    private func take(_ id: UInt64, _ answer: String?) {
        if let waiting, waiting.id == id {
            self.waiting = nil
            waiting.continuation.resume(returning: answer)
        } else {
            answered?(id, answer)
        }
    }

    /// The watch's answer to `id`, or none when it does not come in time.
    @MainActor
    private func answer(_ id: UInt64, _ text: String, session: String?) async -> String? {
        await withCheckedContinuation { continuation in
            waiting?.continuation.resume(returning: nil)
            waiting = (id, continuation)
            WatchLink.tell(WatchState(session: session, question: WatchQuestion(id: String(id), text: text)))
            Task { @MainActor in
                try? await Task.sleep(for: WatchLink.answerWait)
                if let waiting = self.waiting, waiting.id == id {
                    self.waiting = nil
                    waiting.continuation.resume(returning: nil)
                }
            }
        }
    }

    /// The plane's questions on `bridge` while a request of the watch's
    /// runs: a yes/no one goes to the watch; a line has no answer there.
    @MainActor
    private static func answering(_ bridge: Bridge, session: String?) -> Task<Void, Never> {
        Task { @MainActor in
            for await reply in bridge.events {
                guard case let .question(id, _, ask, text) = reply else { continue }
                let answer = ask == .yes ? await shared.answer(id, text, session: session) : nil
                try? await bridge.notify(.answer(question: id, answer: answer))
            }
        }
    }

    // MARK: The work

    /// `work`, with the time iOS gives an app in the background.
    @MainActor
    private static func inBackground(_ work: () async -> WatchState) async -> WatchState {
        let task = UIApplication.shared.beginBackgroundTask(withName: "agl.watch")
        let state = await work()
        UIApplication.shared.endBackgroundTask(task)
        return state
    }

    /// The bridge, connected.
    @MainActor
    private static func connect() async throws -> Bridge {
        guard let pairing = Keychain.load() else {
            throw Failure(String(localized: "Pair the iPhone with agl bridge pair first."))
        }
        let bridge = Bridge(pairing: pairing)
        do {
            try await bridge.connect(lang: daemonLang)
            return bridge
        } catch {
            bridge.close()
            throw error
        }
    }

    /// The sessions the daemon holds.
    @MainActor
    private static func sessions(_ bridge: Bridge) async throws -> [SessionInfo] {
        guard case let .sessions(sessions) = try await bridge.call(.sessions) else {
            throw BridgeError.unexpected("sessions")
        }
        return sessions
    }

    /// The session `target` of the held ones, or the one last opened on
    /// the iPhone, opened.
    @MainActor
    private static func open(_ bridge: Bridge, _ target: String?, in held: [SessionInfo]) async throws
        -> (LastSession, Opened) {
        let session: LastSession
        if let target, let info = held.first(where: { $0.id == target }) {
            session = LastSession(info)
        } else if let last = LastSession.load() {
            session = last
        } else {
            throw Failure(String(localized: "Open a session on the iPhone first."))
        }
        guard case let .opened(opened) = try await bridge.call(.open(session.open)) else {
            throw BridgeError.unexpected("open")
        }
        return (session, opened)
    }

    private static func watchSessions(_ held: [SessionInfo]) -> [WatchSession] {
        held.map { WatchSession(id: $0.id, title: $0.name ?? $0.id, busy: $0.busy) }
    }

    /// The watch's voice, transcribed and said at once (D24).
    @MainActor
    private static func voice(_ data: Data, to target: String?) async -> WatchState {
        var held: [SessionInfo] = []
        do {
            let bridge = try await connect()
            defer { bridge.close() }
            held = try await sessions(bridge)
            let answering = answering(bridge, session: nil)
            defer { answering.cancel() }
            let (last, opened) = try await open(bridge, target, in: held)
            let id = opened.session.id
            let audio = Attached.audio(data, name: "voice.m4a", ext: "m4a")
            guard case let .transcribed(text, _) = try await bridge.call(
                .transcribe(session: id, audio: audio, prompt: nil))
            else { throw BridgeError.unexpected("transcribe") }
            let message = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !message.isEmpty else {
                return WatchState(session: last.title, sessionID: id, error: String(localized: "Nothing was heard."),
                                  sessions: watchSessions(held))
            }
            try await bridge.call(.say(session: id, message: message, attached: [], reasoning: nil))
            return WatchState(session: last.title, sessionID: id, message: message, busy: true,
                              sessions: watchSessions(held))
        } catch {
            return WatchState(error: error.text, sessions: watchSessions(held))
        }
    }

    /// The last message and answer of the session, whether its turn still
    /// runs (D25), and the sessions held (AGL-173 D9).
    @MainActor
    private static func state(of target: String?) async -> WatchState {
        var held: [SessionInfo] = []
        do {
            let bridge = try await connect()
            defer { bridge.close() }
            held = try await sessions(bridge)
            let answering = answering(bridge, session: nil)
            defer { answering.cancel() }
            let (last, opened) = try await open(bridge, target, in: held)
            let id = opened.session.id
            let busy = held.first { $0.id == id }?.busy ?? false
            guard case let .history(_, events, _, writing) = try await bridge.call(.history(session: id)) else {
                throw BridgeError.unexpected("history")
            }
            let latest = Conversation(history: events, writing: writing).last
            return WatchState(session: last.title, sessionID: id, message: latest.message, answer: latest.answer,
                              busy: busy, sessions: watchSessions(held))
        } catch {
            return WatchState(error: error.text, sessions: watchSessions(held))
        }
    }

    /// The turn of the session stopped (AGL-173 D9), then its state.
    @MainActor
    private static func stop(_ target: String?) async -> WatchState {
        guard let id = target ?? LastSession.load()?.id else {
            return WatchState(error: String(localized: "Open a session on the iPhone first."))
        }
        do {
            let bridge = try await connect()
            try await bridge.notify(.stop(session: id))
            // The stop is taken before the connection goes.
            _ = try? await bridge.call(.sessions)
            bridge.close()
        } catch {
            return WatchState(error: error.text)
        }
        return await state(of: id)
    }

    /// `state` to the watch: a message when it listens, else user info,
    /// which waits for it.
    @MainActor
    static func tell(_ state: WatchState) {
        let session = WCSession.default
        guard session.activationState == .activated, session.isWatchAppInstalled else { return }
        if session.isReachable {
            session.sendMessage(state.dictionary, replyHandler: nil) { _ in
                session.transferUserInfo(state.dictionary)
            }
        } else {
            session.transferUserInfo(state.dictionary)
        }
    }

    struct Failure: LocalizedError {
        let errorDescription: String?
        init(_ text: String) { errorDescription = text }
    }
}
