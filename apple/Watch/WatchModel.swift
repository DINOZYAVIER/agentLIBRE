// The watch's state and its link to the iPhone (AGL-083, D3, D24, D25).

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

    @ObservationIgnored private let recorder = Recorder()

    override init() {
        super.init()
        if WCSession.isSupported() {
            WCSession.default.delegate = self
            WCSession.default.activate()
        }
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
        session.transferFile(url, metadata: [Link.kind: Link.Kind.voice.rawValue])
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
        let session = WCSession.default
        guard session.activationState == .activated, !refreshing else { return }
        guard session.isReachable else {
            if state.answer == nil {
                state.error = String(localized: "The iPhone cannot be reached.")
            }
            return
        }
        refreshing = true
        session.sendMessage([Link.kind: Link.Kind.refresh.rawValue], replyHandler: { reply in
            Task { @MainActor in
                self.refreshing = false
                self.take(reply)
            }
        }, errorHandler: { error in
            Task { @MainActor in
                self.refreshing = false
                self.state.error = error.localizedDescription
            }
        })
    }

    private func take(_ dictionary: [String: Any]) {
        guard dictionary[Link.kind] as? String == Link.Kind.state.rawValue else { return }
        sending = false
        let new = WatchState(dictionary)
        // An error keeps what was shown before it.
        if new.error != nil {
            state.error = new.error
            state.busy = false
        } else {
            state = new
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
