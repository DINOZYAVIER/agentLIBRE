// The iPhone's side of the watch (AGL-083, D3, D24, D25): the watch's voice
// said to the session last opened on the iPhone, and that session's state
// when the watch asks. A message from the watch wakes the app in the
// background, for a short time: each request is a connection of its own,
// closed when it is answered.

import AglKit
import Foundation
import UIKit
import WatchConnectivity

final class WatchLink: NSObject, WCSessionDelegate {
    static let shared = WatchLink()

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
        Task { @MainActor in
            let state = await WatchLink.inBackground { await WatchLink.voice(data) }
            WatchLink.tell(state)
        }
    }

    func session(_ session: WCSession, didReceiveMessage message: [String: Any],
                 replyHandler: @escaping ([String: Any]) -> Void) {
        switch message[Link.kind] as? String {
        case Link.Kind.refresh.rawValue:
            Task { @MainActor in
                let state = await WatchLink.inBackground { await WatchLink.state() }
                replyHandler(state.dictionary)
            }
        default:
            // `wake`: the app runs, the file comes.
            replyHandler([:])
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

    /// The bridge, and the session last opened on the iPhone, opened.
    @MainActor
    private static func open() async throws -> (Bridge, LastSession, Opened) {
        guard let pairing = Keychain.load() else {
            throw Failure(String(localized: "Pair the iPhone with agl bridge pair first."))
        }
        guard let last = LastSession.load() else {
            throw Failure(String(localized: "Open a session on the iPhone first."))
        }
        let bridge = Bridge(pairing: pairing)
        do {
            try await bridge.connect(lang: daemonLang)
            guard case let .opened(opened) = try await bridge.call(.open(last.open)) else {
                throw BridgeError.unexpected("open")
            }
            return (bridge, last, opened)
        } catch {
            bridge.close()
            throw error
        }
    }

    /// The watch's voice, transcribed and said at once (D24).
    @MainActor
    private static func voice(_ data: Data) async -> WatchState {
        do {
            let (bridge, last, opened) = try await open()
            defer { bridge.close() }
            let audio = Attached.audio(data, name: "voice.m4a", ext: "m4a")
            guard case let .transcribed(text) = try await bridge.call(
                .transcribe(dir: opened.workspace, plane: last.plane, audio: audio))
            else { throw BridgeError.unexpected("transcribe") }
            let message = text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !message.isEmpty else {
                return WatchState(session: last.title, error: String(localized: "Nothing was heard."))
            }
            try await bridge.call(.say(session: opened.session.id, message: message, attached: [], reasoning: nil))
            return WatchState(session: last.title, message: message, busy: true)
        } catch {
            return WatchState(error: error.text)
        }
    }

    /// The last message and answer of the session, and whether its turn
    /// still runs (D25).
    @MainActor
    private static func state() async -> WatchState {
        do {
            let (bridge, last, opened) = try await open()
            defer { bridge.close() }
            var busy = false
            if case let .sessions(sessions) = try await bridge.call(.sessions) {
                busy = sessions.first { $0.id == opened.session.id }?.busy ?? false
            }
            guard case let .history(_, events) = try await bridge.call(.history(session: opened.session.id)) else {
                throw BridgeError.unexpected("history")
            }
            let latest = Conversation(history: events).last
            return WatchState(session: last.title, message: latest.message, answer: latest.answer, busy: busy)
        } catch {
            return WatchState(error: error.text)
        }
    }

    /// `state` to the watch: a message when it listens, else user info,
    /// which waits for it.
    @MainActor
    private static func tell(_ state: WatchState) {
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
