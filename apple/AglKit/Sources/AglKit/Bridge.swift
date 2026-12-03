// The bridge's client (AGL-083): a WebSocket to `agl-bridge` over TLS, the
// certificate pinned to the pairing's sha256 (D11), the token in
// `Authorization: Bearer` on the upgrade (D10).
//
// The daemon answers some requests from other threads (`open`,
// `transcribe`, `history`), so their replies may pass the replies of later
// requests: `call` sends one request at a time and waits for its reply.
// What the daemon sends unasked (`sent`, `done`, `question`) goes to
// `events`.

import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif
#if canImport(CryptoKit)
import CryptoKit
#endif

public enum BridgeError: Error, Equatable {
    /// The connection is closed, by the bridge (1008: a request off the
    /// allow-list, D21) or broken; `code` is the WebSocket's close code.
    case closed(code: Int, reason: String)
    /// The bridge answered the upgrade with this HTTP status: 401, the
    /// token is not (or no more) paired; 503, no daemon runs.
    case rejected(status: Int)
    /// The certificate is not the paired one.
    case pinMismatch
    /// The daemon refused the request, in the client's language.
    case refused(String)
    /// A reply the request does not take.
    case unexpected(String)
    /// A request sent before `connect` or after `close`.
    case notConnected
}

public final class Bridge: NSObject, @unchecked Sendable {
    public let pairing: Pairing
    /// What the daemon sends unasked: `sent`, `done`, `entered` and
    /// `question`.
    public let events: AsyncStream<Reply>

    private let eventSink: AsyncStream<Reply>.Continuation
    private let gate = Gate()
    private let lock = NSLock()
    private var session: URLSession?
    private var task: URLSessionWebSocketTask?
    private var waiting: CheckedContinuation<Reply, Error>?
    private var ended: BridgeError?
    private var pinFailed = false

    /// Why the connection ended; `nil` while it is open.
    public var ending: BridgeError? { locked { ended } }

    /// The largest message taken: a session's history is one.
    public static let maximumMessageSize = 64 * 1024 * 1024

    public init(pairing: Pairing) {
        self.pairing = pairing
        (events, eventSink) = AsyncStream.makeStream(of: Reply.self)
        super.init()
    }

    /// Opens the WebSocket and says `hello`. `lang`: `en` or `uk`, the
    /// languages of the daemon's texts.
    public func connect(lang: String) async throws {
        try pairing.check()
        var request = URLRequest(url: pairing.endpoint)
        request.setValue("Bearer \(pairing.token)", forHTTPHeaderField: "Authorization")
        request.timeoutInterval = 15
        let session = URLSession(configuration: .ephemeral, delegate: self, delegateQueue: nil)
        let task = session.webSocketTask(with: request)
        task.maximumMessageSize = Bridge.maximumMessageSize
        locked {
            self.session = session
            self.task = task
            ended = nil
        }
        task.resume()
        receive(task)
        let pid = UInt32(ProcessInfo.processInfo.processIdentifier)
        let reply = try await call(.hello(version: protocolVersion, human: true, lang: lang, pid: pid))
        guard case .hello = reply else { throw BridgeError.unexpected("\(reply)") }
    }

    /// Sends `request` and waits for its reply; `refused` throws.
    @discardableResult
    public func call(_ request: Request) async throws -> Reply {
        await gate.enter()
        defer { Task { await gate.leave() } }
        let reply: Reply = try await withCheckedThrowingContinuation { continuation in
            let failed = locked { () -> BridgeError? in
                if let ended { return ended }
                if task == nil { return .notConnected }
                waiting = continuation
                return nil
            }
            if let failed {
                continuation.resume(throwing: failed)
                return
            }
            Task {
                do {
                    try await self.send(request)
                } catch {
                    self.end(error as? BridgeError ?? .unexpected("\(error)"))
                }
            }
        }
        if case let .refused(error) = reply { throw BridgeError.refused(error) }
        return reply
    }

    /// Sends a request that has no reply: `stop`, `answer`.
    public func notify(_ request: Request) async throws {
        let failed: BridgeError? = locked { ended ?? (task == nil ? .notConnected : nil) }
        if let failed { throw failed }
        try await send(request)
    }

    /// Closes the connection; `events` ends.
    public func close() {
        let (task, session) = locked { (self.task, self.session) }
        task?.cancel(with: .normalClosure, reason: nil)
        session?.invalidateAndCancel()
        end(.closed(code: URLSessionWebSocketTask.CloseCode.normalClosure.rawValue, reason: ""))
    }

    private func locked<T>(_ body: () throws -> T) rethrows -> T {
        lock.lock()
        defer { lock.unlock() }
        return try body()
    }

    private func send(_ request: Request) async throws {
        let text: String
        do {
            text = try Wire.encode(request)
        } catch {
            throw BridgeError.unexpected("\(error)")
        }
        guard let task = locked({ self.task }) else { throw BridgeError.notConnected }
        do {
            try await task.send(.string(text))
        } catch {
            throw closedError()
        }
    }

    private func receive(_ task: URLSessionWebSocketTask) {
        Task { [weak self] in
            while true {
                let message: URLSessionWebSocketTask.Message
                do {
                    message = try await task.receive()
                } catch {
                    self?.end(self?.closedError() ?? .notConnected)
                    return
                }
                guard let self else { return }
                // The bridge sends text frames only.
                guard case let .string(text) = message else { continue }
                do {
                    dispatch(try Wire.decode(Reply.self, from: text))
                } catch {
                    end(.unexpected("\(error): \(text.prefix(200))"))
                    task.cancel(with: .protocolError, reason: nil)
                    return
                }
            }
        }
    }

    private func dispatch(_ reply: Reply) {
        switch reply {
        case .sent, .done, .entered, .question:
            eventSink.yield(reply)
        default:
            let waiting = locked {
                let waiting = self.waiting
                self.waiting = nil
                return waiting
            }
            if let waiting {
                waiting.resume(returning: reply)
            } else {
                eventSink.yield(reply)
            }
        }
    }

    private func closedError() -> BridgeError {
        locked {
            if pinFailed { return .pinMismatch }
            if let http = task?.response as? HTTPURLResponse, http.statusCode != 101 {
                return .rejected(status: http.statusCode)
            }
            let code = task?.closeCode.rawValue ?? 0
            let reason = task?.closeReason.map { String(decoding: $0, as: UTF8.self) } ?? ""
            return .closed(code: code, reason: reason)
        }
    }

    /// The connection is over: the waiting call fails, `events` ends.
    private func end(_ error: BridgeError) {
        let waiting = locked {
            if ended == nil { ended = error }
            let waiting = self.waiting
            self.waiting = nil
            return waiting
        }
        waiting?.resume(throwing: error)
        eventSink.finish()
    }
}

extension Bridge: URLSessionWebSocketDelegate {
    public func urlSession(
        _ session: URLSession, didReceive challenge: URLAuthenticationChallenge,
        completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
    ) {
        #if canImport(Security) && canImport(CryptoKit)
        guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
              let trust = challenge.protectionSpace.serverTrust
        else {
            completionHandler(.performDefaultHandling, nil)
            return
        }
        // The certificate is the bridge's own, made by itself: no CA vouches
        // for it, its sha256 does (D11).
        if let leaf = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first,
           Bridge.sha256Hex(SecCertificateCopyData(leaf) as Data) == pairing.sha256 {
            completionHandler(.useCredential, URLCredential(trust: trust))
        } else {
            locked { pinFailed = true }
            completionHandler(.cancelAuthenticationChallenge, nil)
        }
        #else
        completionHandler(.cancelAuthenticationChallenge, nil)
        #endif
    }

    public func urlSession(
        _ session: URLSession, webSocketTask: URLSessionWebSocketTask, didOpenWithProtocol protocol: String?
    ) {}

    public func urlSession(
        _ session: URLSession, webSocketTask: URLSessionWebSocketTask,
        didCloseWith closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?
    ) {
        let reason = reason.map { String(decoding: $0, as: UTF8.self) } ?? ""
        end(.closed(code: closeCode.rawValue, reason: reason))
    }

    #if canImport(CryptoKit)
    static func sha256Hex(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }
    #endif
}

/// One call at a time.
actor Gate {
    private var busy = false
    private var queue: [CheckedContinuation<Void, Never>] = []

    func enter() async {
        if busy {
            await withCheckedContinuation { queue.append($0) }
        } else {
            busy = true
        }
    }

    func leave() {
        if queue.isEmpty {
            busy = false
        } else {
            queue.removeFirst().resume()
        }
    }
}
