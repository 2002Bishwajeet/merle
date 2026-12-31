import Foundation
import Testing

@testable import Merle

@MainActor
struct SnoozedTests {
    private func snoozed(_ count: Int) async throws -> (MailList, [Chosen], [Date]) {
        let list = try await samples()
        let rows = Array(list.lines.compactMap(\.id.thread).prefix(count))
        let calendar = Calendar.current
        // The later one first.
        let times = (0..<count).map { calendar.date(byAdding: .day, value: 3 - $0, to: .now)! }
        for (row, time) in zip(rows, times) { try await list.snooze([row], until: time) }
        await list.open(.snoozed)
        return (list, rows, times)
    }

    @Test func whatIsSnoozedIsListedBySoonestDue() async throws {
        let (list, rows, times) = try await snoozed(2)
        #expect(list.title == "Snoozed" && list.status == "2 waiting" && !list.isInbox)
        #expect(list.snoozed.map(\.chosen) == [rows[1], rows[0]])
        #expect(list.snoozed.map(\.until.timeHeading) == [times[1], times[0]].map(\.timeHeading))
        await list.openInbox(of: list.scope)
        #expect(list.place == .mail && !list.lists(rows[0]))
        #expect(list.snoozed.isEmpty && list.snoozedCount == 2, "they are only read while they show")
    }

    @Test func oneComesBackNowAndUndoSnoozesItAgain() async throws {
        let (list, rows, _) = try await snoozed(2)
        await list.unsnooze(rows[0])
        #expect(list.toast?.text == "Back in Inbox" && list.snoozed.map(\.chosen) == [rows[1]] && list.lists(rows[0]))
        await list.undo(try #require(list.toast))
        #expect(list.snoozed.map(\.chosen) == [rows[1], rows[0]] && !list.lists(rows[0]))
    }

    @Test func anotherTimePutsItInItsNewPlace() async throws {
        let (list, rows, _) = try await snoozed(2)
        let soon = Date.now.addingTimeInterval(3_600)
        try await list.snooze([rows[0]], until: soon)
        #expect(list.snoozed.map(\.chosen) == rows)
        #expect(abs(try #require(list.snoozed.first).until.timeIntervalSince(soon)) < 1)
    }

    /// Nothing else has it read again once the earlier time comes.
    @Test func anEarlierTimeIsWaitedFor() async throws {
        let (list, rows, _) = try await snoozed(1)
        try await list.snooze([rows[0]], until: .now.addingTimeInterval(1.5))
        try await until { list.lists(rows[0]) }
        #expect(list.snoozed.isEmpty && list.status == "")
    }
}
