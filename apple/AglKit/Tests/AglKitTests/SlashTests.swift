// The REPL's commands on a device (AGL-173, D7), as agentlibre-chat's
// slash.rs reads them.

import XCTest
@testable import AglKit

final class SlashTests: XCTestCase {
    private func parse(_ text: String, busy: Bool = false) -> Slash {
        Slash.parse(text, session: "s", reasoning: "low", busy: busy)
    }

    func testAMessageIsNoCommand() {
        XCTAssertEqual(parse("  hi \n"), .message("hi"))
    }

    func testTheSessionsCommands() {
        XCTAssertEqual(parse("/new"), .request(.new(session: "s")))
        XCTAssertEqual(parse("/compact"), .request(.compact(session: "s", reasoning: "low")))
        XCTAssertEqual(parse("/rename tea time"), .request(.rename(session: "s", name: "tea time")))
        XCTAssertEqual(parse("/rename"), .usage(.rename))
    }

    func testThink() {
        XCTAssertEqual(parse("/think"), .showThink)
        XCTAssertEqual(parse("/think xhigh"), .think("xhigh"))
        XCTAssertEqual(parse("/think much"), .usage(.think))
        // A level is set while a turn runs too, as in the REPL.
        XCTAssertEqual(parse("/think off", busy: true), .think("off"))
    }

    func testRemember() {
        XCTAssertEqual(parse("/remember editor | helix"),
                       .request(.remember(session: "s", name: "editor", text: "helix", workspace: false)))
        XCTAssertEqual(parse("/remember --workspace editor | helix"),
                       .request(.remember(session: "s", name: "editor", text: "helix", workspace: true)))
        XCTAssertEqual(parse("/remember I use helix"),
                       .request(.say(session: "s", message: "remember: I use helix", attached: [], reasoning: "low")))
        XCTAssertEqual(parse("/remember | helix"), .usage(.remember))
        XCTAssertEqual(parse("/remember"), .usage(.remember))
    }

    func testMemory() {
        XCTAssertEqual(parse("/memory list"), .request(.look(session: "s", look: .list)))
        XCTAssertEqual(parse("/memory show editor"), .request(.look(session: "s", look: .show(name: "editor"))))
        XCTAssertEqual(parse("/memory remove editor"), .confirmRemove(name: "editor"))
        XCTAssertEqual(parse("/memory remove editor --yes"), .request(.remove(session: "s", name: "editor")))
        XCTAssertEqual(parse("/memory remove"), .usage(.memory))
        XCTAssertEqual(parse("/memory"), .usage(.memory))
    }

    func testACommandWaitsForTheTurn() {
        XCTAssertEqual(parse("/new", busy: true), .busy)
        XCTAssertEqual(parse("/memory list", busy: true), .busy)
    }

    func testTheCommandsOfElsewhere() {
        XCTAssertEqual(parse("/function coder"), .notHere("/function"))
        XCTAssertEqual(parse("/plane"), .notHere("/plane"))
        XCTAssertEqual(parse("/nope"), .unknown("/nope"))
    }
}
