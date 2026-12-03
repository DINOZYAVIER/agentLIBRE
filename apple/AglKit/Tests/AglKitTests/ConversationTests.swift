// The rows of a conversation, as agentlibre-chat's model makes them.

import XCTest
@testable import AglKit

final class ConversationTests: XCTestCase {
    private func call(_ id: String, _ command: String) -> ToolCall {
        ToolCall(id: id, name: "bash", args: [Arg(name: "command", value: .text(command))])
    }

    func testThePastFoldsTheCallsBetweenTexts() {
        let conversation = Conversation(history: [
            .user("what is here?"),
            .call(text: "let me look", call: call("c1", "ls\n-la"), summary: "ls"),
            .result(id: "c1", outcome: .fail, content: "no\n"),
            .call(text: nil, call: call("c2", "pwd"), summary: "pwd"),
            .answer("two files"),
            .stop(.interrupted),
            .stop(.stepLimit),
        ])
        let rows = conversation.rows
        XCTAssertEqual(rows.map(\.who), [.you, .agent, .steps, .agent, .note(.stoppedFor(.stepLimit, why: nil))])
        XCTAssertEqual(rows[2].steps.map(\.argument), ["ls", "pwd"])
        XCTAssertEqual(rows[2].steps[0].output, "no")
        XCTAssertTrue(rows[2].steps[0].failed)
        XCTAssertEqual(conversation.last.message, "what is here?")
        XCTAssertEqual(conversation.last.answer, "two files")
    }

    func testTheArrivingTextBecomesTheAnswer() {
        var conversation = Conversation()
        conversation.said("hi")
        conversation.sent(.report(.actionText("Hel")))
        conversation.sent(.report(.actionText("lo")))
        XCTAssertEqual(conversation.rows.last?.text, "Hello")
        conversation.sent(.report(.event(.answer("Hello!"))))
        conversation.sent(.report(.actionText("more")))
        XCTAssertEqual(conversation.rows.map(\.text), ["hi", "Hello!", "more"])
    }

    func testTheTextBeforeACallIsItsText() {
        var conversation = Conversation()
        conversation.sent(.report(.actionText("  ")))
        conversation.sent(.report(.event(.call(text: nil, call: call("c1", "ls"), summary: "ls"))))
        XCTAssertEqual(conversation.rows.map(\.who), [.steps])
        conversation.sent(.report(.actionText("loo")))
        conversation.sent(.report(.event(.call(text: "look", call: call("c2", "pwd"), summary: "pwd"))))
        XCTAssertEqual(conversation.rows.map(\.who), [.steps, .agent, .steps])
        XCTAssertEqual(conversation.rows[1].text, "look")
    }

    func testAStopIsANote() {
        var conversation = Conversation()
        let view = SessionView(id: "s", name: nil, plane: nil, outputs: "", unfinished: nil, media: [0, 0, 0])
        conversation.done(Done(turn: .ok(.stopped(.interrupted)), why: nil, said: nil, session: view))
        conversation.done(Done(turn: .ok(.stopped(.contextFull)), why: "full", said: nil, session: view))
        conversation.done(Done(turn: .err("no server"), why: nil, said: .err("no store"), session: view))
        XCTAssertEqual(conversation.rows.map(\.who), [
            .note(.stopped), .note(.stoppedFor(.contextFull, why: "full")),
            .note(.error("no server")), .note(.error("no store")),
        ])
    }

    func testAWakeIsANoteOfItsFlow() throws {
        let event = try Wire.decode(Event.self, from: #"{"wake":{"flow":"relaunch","text":"it is up"}}"#)
        XCTAssertEqual(event, .wake(flow: "relaunch", text: "it is up"))
        let encoded = try JSONSerialization.jsonObject(with: Data(Wire.encode(event).utf8)) as! [String: Any]
        XCTAssertEqual(encoded as NSDictionary, ["wake": ["flow": "relaunch", "text": "it is up"]] as NSDictionary)
        let conversation = Conversation(history: [
            .wake(flow: "relaunch", text: "it is up"),
            .answer("back now"),
        ])
        XCTAssertEqual(conversation.rows.map(\.who), [.note(.wake(flow: "relaunch", text: "it is up")), .agent])
    }

    func testALongArgumentIsCut() {
        let long = String(repeating: "x", count: 100)
        XCTAssertEqual(Conversation.cut(long).count, Conversation.argumentChars)
        let lines = (1...30).map(String.init).joined(separator: "\n")
        XCTAssertEqual(Conversation.output(lines).split(separator: "\n").count, Conversation.outputLines + 1)
    }

    func testTheDaemonsLineAboutTheEngineIsANote() {
        // AGL-173, D8: AGL-168's line, in the past and as it comes.
        var conversation = Conversation(history: [.system(text: "pushed out", failed: true)])
        conversation.sent(.report(.event(.system(text: "again", failed: true))))
        XCTAssertEqual(conversation.rows.map(\.who), [
            .note(.system("pushed out", failed: true)), .note(.system("again", failed: true)),
        ])
    }

    func testACommandsLinesAreNotes() {
        var conversation = Conversation()
        let said = Said(lines: [.output("renamed"), .refusal("no such memory")], memory: nil, content: nil,
                        failed: false, interrupted: false, recordError: nil)
        let view = SessionView(id: "s", name: nil, plane: nil, outputs: "", unfinished: nil, media: [0, 0, 0])
        conversation.done(Done(turn: nil, why: nil, said: .ok(said), session: view))
        XCTAssertEqual(conversation.rows.map(\.who), [
            .note(.told("renamed", failed: false)), .note(.told("no such memory", failed: true)),
        ])
    }

    func testTheRunningTurnsTextGoesOn() {
        var conversation = Conversation(history: [.user("hi")], writing: Writing(thinking: "", text: "Hel"))
        conversation.sent(.report(.actionText("lo")))
        XCTAssertEqual(conversation.rows.map(\.text), ["hi", "Hello"])
    }
}
