// What the iOS app keeps: the pairing in the Keychain (D10), and the
// session last opened, which the watch speaks to (D14, D24).

import AglKit
import Foundation
import Security

enum Keychain {
    private static let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "agl.bridge",
        kSecAttrAccount as String: "pairing",
    ]

    static func load() -> Pairing? {
        var query = Keychain.query
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess,
              let data = item as? Data,
              let pairing = try? JSONDecoder().decode(Pairing.self, from: data)
        else { return nil }
        return pairing
    }

    /// The pairing, readable after the first unlock: the watch wakes the
    /// app in the background, the iPhone locked (D3).
    static func save(_ pairing: Pairing) throws {
        remove()
        var item = Keychain.query
        item[kSecValueData as String] = try JSONEncoder().encode(pairing)
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(item as CFDictionary, nil)
        guard status == errSecSuccess else {
            throw NSError(domain: NSOSStatusErrorDomain, code: Int(status))
        }
    }

    static func remove() {
        SecItemDelete(Keychain.query as CFDictionary)
    }
}

/// A session as the app reopens it: `open` with `resume` (D9).
struct LastSession: Codable, Equatable {
    var id: String
    var workspace: String
    var plane: String?
    var title: String

    init(_ info: SessionInfo) {
        id = info.id
        workspace = info.workspace
        plane = info.plane
        title = info.name ?? info.id
    }

    init(_ past: PastSession) {
        id = past.id
        workspace = past.workspace
        plane = past.plane
        title = past.name ?? past.first
    }

    var open: Open { Open(dir: workspace, plane: plane, resume: id) }

    private static let key = "lastSession"

    static func load() -> LastSession? {
        UserDefaults.standard.data(forKey: key).flatMap { try? JSONDecoder().decode(LastSession.self, from: $0) }
    }

    func save() {
        UserDefaults.standard.set(try? JSONEncoder().encode(self), forKey: LastSession.key)
    }
}

/// The daemon's language for the app's: its texts are in Ukrainian or
/// English (D23).
var daemonLang: String {
    Bundle.main.preferredLocalizations.first == "uk" ? "uk" : "en"
}

extension BridgeError {
    /// What went wrong, in the app's language.
    var text: String {
        switch self {
        case let .refused(error): return error
        case .pinMismatch: return String(localized: "The bridge's certificate is not the paired one.")
        case .rejected(status: 401): return String(localized: "The bridge does not know this iPhone: pair it again.")
        case .rejected(status: 503): return String(localized: "No agl daemon runs on the computer.")
        case let .rejected(status): return String(localized: "The bridge refused the connection (HTTP \(status)).")
        case .closed(code: 1008, _): return String(localized: "The bridge refused a request.")
        case let .closed(code, reason) where code != 0 && !reason.isEmpty:
            return String(localized: "The connection closed: \(reason).")
        case .closed: return String(localized: "The bridge cannot be reached.")
        case let .unexpected(what): return String(localized: "An unexpected reply: \(what)")
        case .notConnected: return String(localized: "Not connected.")
        }
    }
}

extension Error {
    var text: String {
        (self as? BridgeError)?.text ?? localizedDescription
    }
}
