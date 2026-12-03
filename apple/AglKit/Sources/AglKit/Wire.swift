// The shapes of serde's JSON that the protocol's types take (AGL-083, D9):
// an enum tagged inside (`{"request":"say",...}`), an enum tagged outside
// (`"over"`, `{"line":"..."}`, `{"retry":{"attempt":1,"max":3}}`) and
// Rust's `Result` (`{"Ok":...}`, `{"Err":"..."}`).

import Foundation

/// A key named by any string.
struct WireKey: CodingKey {
    let stringValue: String
    var intValue: Int? { nil }

    init(_ name: String) { stringValue = name }
    init?(stringValue: String) { self.init(stringValue) }
    init?(intValue: Int) { nil }
}

extension KeyedDecodingContainer where K == WireKey {
    func get<T: Decodable>(_ name: String) throws -> T {
        try decode(T.self, forKey: WireKey(name))
    }

    /// A field that may be `null` or missing, as serde's `Option`.
    func opt<T: Decodable>(_ name: String) throws -> T? {
        try decodeIfPresent(T.self, forKey: WireKey(name))
    }
}

extension KeyedEncodingContainer where K == WireKey {
    mutating func put<T: Encodable>(_ value: T, _ name: String) throws {
        try encode(value, forKey: WireKey(name))
    }

    /// Nothing for `nil`, as serde's `skip_serializing_if = "Option::is_none"`.
    mutating func some<T: Encodable>(_ value: T?, _ name: String) throws {
        if let value { try encode(value, forKey: WireKey(name)) }
    }

    /// Nothing for an empty array, as serde's `skip_serializing_if = "Vec::is_empty"`.
    mutating func many<T: Encodable>(_ values: [T], _ name: String) throws {
        if !values.isEmpty { try encode(values, forKey: WireKey(name)) }
    }

    /// `null` for `nil`, as serde writes `None`.
    mutating func opt<T: Encodable>(_ value: T?, _ name: String) throws {
        if let value {
            try encode(value, forKey: WireKey(name))
        } else {
            try encodeNil(forKey: WireKey(name))
        }
    }
}

/// A variant of an enum tagged outside: its name, and the object holding
/// its content, `nil` for a unit variant written as a string.
struct Outside {
    let tag: String
    let container: KeyedDecodingContainer<WireKey>?

    init(from decoder: Decoder) throws {
        if let tag = try? decoder.singleValueContainer().decode(String.self) {
            self.tag = tag
            container = nil
            return
        }
        let container = try decoder.container(keyedBy: WireKey.self)
        guard container.allKeys.count == 1, let key = container.allKeys.first else {
            throw DecodingError.dataCorrupted(.init(
                codingPath: decoder.codingPath,
                debugDescription: "an enum's variant is one key, not \(container.allKeys.map(\.stringValue))"))
        }
        tag = key.stringValue
        self.container = container
    }

    /// A newtype variant's content.
    func value<T: Decodable>() throws -> T {
        try content().get(tag)
    }

    /// A struct variant's fields.
    func fields() throws -> KeyedDecodingContainer<WireKey> {
        try content().nestedContainer(keyedBy: WireKey.self, forKey: WireKey(tag))
    }

    private func content() throws -> KeyedDecodingContainer<WireKey> {
        guard let container else {
            throw DecodingError.dataCorrupted(.init(
                codingPath: [], debugDescription: "the variant \(tag) has content"))
        }
        return container
    }

    func unknown() -> Error {
        DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "no variant \(tag)"))
    }
}

extension Encoder {
    /// A unit variant of an enum tagged outside.
    func unit(_ tag: String) throws {
        var container = singleValueContainer()
        try container.encode(tag)
    }

    /// A newtype variant of an enum tagged outside.
    func newtype<T: Encodable>(_ tag: String, _ value: T) throws {
        var container = self.container(keyedBy: WireKey.self)
        try container.put(value, tag)
    }

    /// A struct variant of an enum tagged outside, its fields written by
    /// `fields`.
    func fields(_ tag: String, _ fields: (inout KeyedEncodingContainer<WireKey>) throws -> Void) throws {
        var container = self.container(keyedBy: WireKey.self)
        var nested = container.nestedContainer(keyedBy: WireKey.self, forKey: WireKey(tag))
        try fields(&nested)
    }

    /// An enum tagged inside: the tag under `key`, then the fields.
    func tagged(
        _ key: String, _ tag: String,
        _ fields: (inout KeyedEncodingContainer<WireKey>) throws -> Void = { _ in }
    ) throws {
        var container = self.container(keyedBy: WireKey.self)
        try container.put(tag, key)
        try fields(&container)
    }
}

/// Rust's `Result<T, String>` as serde writes it.
public enum Fallible<T> {
    case ok(T)
    case err(String)
}

extension Fallible: Equatable where T: Equatable {}
extension Fallible: Sendable where T: Sendable {}

extension Fallible: Codable where T: Codable {
    public init(from decoder: Decoder) throws {
        let variant = try Outside(from: decoder)
        switch variant.tag {
        case "Ok": self = .ok(try variant.value())
        case "Err": self = .err(try variant.value())
        default: throw variant.unknown()
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case .ok(let value): try encoder.newtype("Ok", value)
        case .err(let error): try encoder.newtype("Err", error)
        }
    }
}

/// The protocol's JSON, one message a line or a WebSocket text frame.
public enum Wire {
    public static func encode<T: Encodable>(_ message: T) throws -> String {
        let data = try JSONEncoder().encode(message)
        return String(decoding: data, as: UTF8.self)
    }

    public static func decode<T: Decodable>(_ type: T.Type, from text: String) throws -> T {
        try JSONDecoder().decode(type, from: Data(text.utf8))
    }
}
