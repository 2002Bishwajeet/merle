import Foundation
import Testing

@testable import Merle

@MainActor
struct InboxTests {
    private func inbox() -> Inbox {
        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        return Inbox { try Mail(directory: directory, key: Data(repeating: 0x11, count: 32)) }
    }

    @Test func aRowIsThereOnceItsPageIsShown() async throws {
        let inbox = inbox()
        await inbox.load()
        #expect(inbox.phase == .ready)
        #expect(inbox.ids.count == 10_000)
        #expect(inbox.row(at: 0) == nil)
        await inbox.show(0)
        let row = try #require(inbox.row(at: 0))
        #expect(row.unread)
        #expect(row.sender == "Print shop")
    }

    @Test func pagesFarFromTheScreenAreLetGo() async {
        let inbox = inbox()
        await inbox.load()
        for page in 0..<20 { await inbox.show(page * Inbox.pageSize) }
        #expect(inbox.row(at: 0) == nil)
        #expect(inbox.row(at: 19 * Inbox.pageSize) != nil)
    }

    @Test func aStoreThatCannotOpenSaysWhy() async {
        let inbox = Inbox { try Mail(directory: .temporaryDirectory.appending(path: UUID().uuidString), key: Data(count: 5)) }
        await inbox.load()
        guard case .failed(let reason) = inbox.phase else {
            Issue.record("the inbox opened with a short key")
            return
        }
        #expect(!reason.isEmpty)
    }

    @Test func theKeychainGivesTheSameKeyAgain() throws {
        let key = try StoreKey.load()
        #expect(key.count == 32)
        #expect(try StoreKey.load() == key)
    }
}
