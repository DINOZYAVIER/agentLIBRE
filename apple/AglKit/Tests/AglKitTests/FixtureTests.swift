// The protocol's contract (AGL-083, D16): every line the Rust tests write to
// `crates/agentlibre-proto/fixtures` decodes, and encodes back to the same
// JSON (a missing field and a `null` are the same to serde's `Option`).

import Foundation
import XCTest
@testable import AglKit

final class FixtureTests: XCTestCase {
    /// The lines of a fixture, read from the checkout.
    private func lines(_ name: String) throws -> [String] {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // AglKitTests
            .deletingLastPathComponent() // Tests
            .deletingLastPathComponent() // AglKit
            .deletingLastPathComponent() // apple
            .deletingLastPathComponent() // the repository
        let file = root.appendingPathComponent("crates/agentlibre-proto/fixtures/\(name)")
        let text = try String(contentsOf: file, encoding: .utf8)
        let lines = text.split(separator: "\n").map(String.init)
        XCTAssertFalse(lines.isEmpty, "\(file.path) is empty")
        return lines
    }

    /// The JSON of `text`, its `null`s dropped.
    private func json(_ text: String) throws -> NSObject {
        let object = try JSONSerialization.jsonObject(with: Data(text.utf8), options: [.fragmentsAllowed])
        return dropNulls(object) as! NSObject
    }

    private func dropNulls(_ object: Any) -> Any {
        switch object {
        case let dictionary as [String: Any]:
            return dictionary.filter { !($0.value is NSNull) }.mapValues(dropNulls)
        case let array as [Any]:
            return array.map(dropNulls)
        default:
            return object
        }
    }

    private func roundTrip<T: Codable & Equatable>(_ type: T.Type, _ name: String) throws {
        for line in try lines(name) {
            let message = try Wire.decode(type, from: line)
            let written = try Wire.encode(message)
            XCTAssertEqual(try json(written), try json(line), "\(line)\n\(written)")
            XCTAssertEqual(try Wire.decode(type, from: written), message, line)
        }
    }

    func testEveryRequestRoundTrips() throws {
        try roundTrip(Request.self, "requests.jsonl")
    }

    func testEveryReplyRoundTrips() throws {
        try roundTrip(Reply.self, "replies.jsonl")
    }

    func testTheOpenOfTheAppIsWhatTheBridgeTakes() throws {
        let open = Request.open(Open(dir: "/w", plane: "work", resume: "s1"))
        let object = try json(Wire.encode(open)) as! [String: Any] as NSDictionary
        XCTAssertEqual(object, [
            "request": "open", "dir": "/w", "plane": "work", "resume": "s1",
            "yes": false, "one_request": false, "start_server": false,
        ] as NSDictionary)
    }

    func testAnUnknownVariantFails() {
        XCTAssertThrowsError(try Wire.decode(Request.self, from: #"{"request":"nope"}"#))
        XCTAssertThrowsError(try Wire.decode(Sent.self, from: #""nope""#))
        XCTAssertThrowsError(try Wire.decode(Sent.self, from: #"{"line":"a","over":null}"#))
    }
}

final class PairingTests: XCTestCase {
    let good = #"{"v":1,"url":"wss://10.8.0.2:18443","token":"t0k","sha256":"\#(String(repeating: "ab", count: 32))","name":"iphone"}"#

    func testAPairingParses() throws {
        let pairing = try Pairing.parse(good)
        XCTAssertEqual(pairing.endpoint.host, "10.8.0.2")
        XCTAssertEqual(pairing.endpoint.port, 18443)
        XCTAssertEqual(pairing.name, "iphone")
    }

    func testABadPairingIsRefused() {
        XCTAssertThrowsError(try Pairing.parse("hello")) { XCTAssertEqual($0 as? Pairing.Invalid, .notJSON) }
        let ws = good.replacingOccurrences(of: "wss://", with: "ws://")
        XCTAssertThrowsError(try Pairing.parse(ws)) { XCTAssertEqual($0 as? Pairing.Invalid, .url("ws://10.8.0.2:18443")) }
        let v2 = good.replacingOccurrences(of: #""v":1"#, with: #""v":2"#)
        XCTAssertThrowsError(try Pairing.parse(v2)) { XCTAssertEqual($0 as? Pairing.Invalid, .version(2)) }
        let upper = good.replacingOccurrences(of: "ab", with: "AB")
        XCTAssertThrowsError(try Pairing.parse(upper))
    }

    #if canImport(CryptoKit)
    func testTheFingerprintIsLowercaseHex() {
        XCTAssertEqual(
            Bridge.sha256Hex(Data("abc".utf8)),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    }
    #endif
}
