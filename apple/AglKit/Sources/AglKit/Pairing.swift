// What `agl bridge pair <name>` shows as a QR code (AGL-083, D10, D21):
// the bridge's address, the device's token and the sha256 of the bridge's
// certificate, which the app pins (D11).

import Foundation

public struct Pairing: Equatable, Sendable, Codable {
    /// The version of the QR code's JSON.
    public var v: Int
    /// `wss://<address>:<port>`.
    public var url: String
    /// The device's token, 256 bits; the computer keeps only its sha256.
    public var token: String
    /// The sha256 of the bridge's certificate (DER), lowercase hex.
    public var sha256: String
    /// The device's name, as `agl bridge pair` was given it.
    public var name: String

    public init(v: Int = 1, url: String, token: String, sha256: String, name: String) {
        self.v = v
        self.url = url
        self.token = token
        self.sha256 = sha256
        self.name = name
    }

    public enum Invalid: Error, Equatable {
        case notJSON
        case version(Int)
        case url(String)
        case token
        case sha256(String)
    }

    /// The pairing a QR code holds, checked.
    public static func parse(_ text: String) throws -> Pairing {
        guard let pairing = try? Wire.decode(Pairing.self, from: text) else { throw Invalid.notJSON }
        try pairing.check()
        return pairing
    }

    public func check() throws {
        guard v == 1 else { throw Invalid.version(v) }
        guard let url = URL(string: url), url.scheme == "wss", url.host != nil, url.port != nil else {
            throw Invalid.url(url)
        }
        guard !token.isEmpty else { throw Invalid.token }
        let hex = Set("0123456789abcdef")
        guard sha256.count == 64, sha256.allSatisfy(hex.contains) else { throw Invalid.sha256(sha256) }
    }

    /// `url` as a URL; `check` holds it valid.
    public var endpoint: URL { URL(string: url)! }
}
