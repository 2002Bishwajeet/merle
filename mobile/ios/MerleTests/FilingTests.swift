import Foundation
import Testing

@testable import Merle

@MainActor
struct FilingTests {
    private func isListed(_ reader: Reader, in list: MailList) -> Bool { list.lines.contains { $0.id == .thread(reader.thread) } }

    private func folder(_ role: FolderRole, of list: MailList) throws -> Folder { try #require(list.folders.first { $0.role == role }) }

    /// Expects the conversation to be gone, in `other` if it was moved, with `words` said, and there again after Undo.
    private func leavesAndComesBack(_ reader: Reader, in list: MailList, to other: FolderRole? = nil, saying words: String) async throws {
        #expect(!isListed(reader, in: list))
        if let other {
            let there = try await list.mail.lines(of: folder(other, of: list), tab: nil)
            #expect(there.contains { $0.id == .thread(reader.thread) }, "it isn't in \(other)")
        }
        #expect(list.toast?.text == words)
        await list.undo(try #require(list.toast))
        #expect(isListed(reader, in: list))
    }

    /// Read in Sent, whose newest email is the user's own though Nora answered it since.
    @Test func whatCanBeDoneGoesByTheNewestEmailOfTheFolder() async throws {
        let list = try await samples()
        await list.choose(try folder(.sent, of: list))
        await list.show(0)
        let thread = try #require(list.rows.keys.first)
        let reader = Reader(thread: thread, folder: try #require(list.folder), mail: list.mail)
        await reader.load()
        #expect(reader.newest?.sender.name == "Nora Lindqvist")
        #expect(reader.here?.sender.email == list.account.person.email && reader.here?.canMove == true)
    }

    @Test func aMovedConversationIsInTheOtherFolderUntilUndo() async throws {
        let list = try await samples()
        let reader = try await open("Invoice 218", in: list)
        #expect(reader.newest?.canMove == true)
        await list.move(reader.thread, in: reader.folder, to: try folder(.archive, of: list))
        try await leavesAndComesBack(reader, in: list, to: .archive, saying: "Moved to Archive")
    }

    @Test func junkGoesToJunkAndNotJunkBackToTheInbox() async throws {
        let list = try await samples()
        let reader = try await open("Two proofs of the winter poster", in: list)
        #expect(reader.newest?.canJunk == true && reader.newest?.canUnjunk == false)
        await list.junk(reader.thread, in: reader.folder)
        try await leavesAndComesBack(reader, in: list, to: .junk, saying: "Moved to Junk")

        await list.choose(try folder(.junk, of: list))
        let parcel = try await open("Your parcel is waiting for a fee", in: list)
        #expect(parcel.newest?.canJunk == false && parcel.newest?.canUnjunk == true)
        await list.notJunk(parcel.thread, in: parcel.folder)
        try await leavesAndComesBack(parcel, in: list, to: .inbox, saying: "Moved to Inbox")
    }

    @Test func aSnoozedConversationComesBackWithUndoAsItWas() async throws {
        let list = try await samples()
        let reader = try await open("Invoice 218", in: list)
        let times = await SnoozeTime.toCome()
        #expect(times.map(\.label).suffix(2) == ["Tomorrow", "Next week"])
        #expect(times.allSatisfy { $0.at > .now })
        let tomorrow = try #require(times.first { $0.label == "Tomorrow" }).at
        #expect(Calendar.current.dateComponents([.hour, .minute], from: tomorrow) == DateComponents(hour: 8, minute: 0))
        try await list.snooze(reader.thread, in: reader.folder, until: tomorrow)
        try await leavesAndComesBack(reader, in: list, saying: "Snoozed until \(tomorrow.inSentence)")
        await list.show(0)
        #expect(list.rows[reader.thread]?.unread == false)
    }

    @Test func aSnoozedConversationComesBackByItselfUnread() async throws {
        let list = try await samples()
        let reader = try await open("Invoice 218", in: list)
        try await list.snooze(reader.thread, in: reader.folder, until: .now.addingTimeInterval(2))
        #expect(!isListed(reader, in: list))
        try await until { isListed(reader, in: list) }
        await list.show(0)
        #expect(list.rows[reader.thread]?.unread == true)
    }

    @Test func undoOfALaterTimeBringsItBackAtTheEarlierOne() async throws {
        let list = try await samples()
        let reader = try await open("Invoice 218", in: list)
        try await list.snooze(reader.thread, in: reader.folder, until: .now.addingTimeInterval(4))
        try await list.snooze(reader.thread, in: reader.folder, until: .now.addingTimeInterval(3600))
        // By now it waits for the later time.
        try await Task.sleep(for: .milliseconds(500))
        await list.undo(try #require(list.toast))
        #expect(!isListed(reader, in: list))
        try await until { isListed(reader, in: list) }
    }

    @Test func aTimeThatPassedIsRefusedAndTheConversationStays() async throws {
        let list = try await samples()
        let reader = try await open("Invoice 218", in: list)
        let refused = await #expect(throws: MailError.self) {
            try await list.snooze(reader.thread, in: reader.folder, until: .now.addingTimeInterval(-60))
        }
        #expect(refused?.words == "Pick a time that hasn't passed yet." && list.toast == nil)
        #expect(isListed(reader, in: list))
    }

    /// Snoozed behind the list's back, so that nothing waits for the time: as when the app was ended or asleep.
    @Test(arguments: ["start", "front"])
    func whatBecameDueMeanwhileComesBackAtTheStartAndAtTheFront(at moment: String) async throws {
        let list = try await samples()
        let reader = try await open("Sketch of the programme", in: list)
        let session = Session { [mail = list.mail] in mail }
        if moment == "front" {
            await session.load()
            // Nothing is snoozed yet, so what the start began is over.
            await session.shownList?.waking?.value
        }
        let due = Date.now.addingTimeInterval(1)
        _ = try await list.mail.snooze(reader.thread, in: reader.folder, until: due)
        if let shown = session.shownList {
            await shown.refresh()
            #expect(!isListed(reader, in: shown))
        }
        try await until { due.addingTimeInterval(0.1) < .now }
        if moment == "front" { session.isOnScreen(true) } else { await session.load() }
        let shown = try #require(session.shownList)
        try await until { isListed(reader, in: shown) }
        session.isOnScreen(false)
    }

    @Test func aTimeToComeIsSaidWithItsDayUnlessItIsToday() throws {
        let calendar = Calendar.current
        let nextWeek = try #require(calendar.date(byAdding: .day, value: 3, to: .now))
        let (day, time) = (nextWeek.formatted(.dateTime.weekday(.wide)), nextWeek.formatted(date: .omitted, time: .shortened))
        #expect(nextWeek.soon == "\(day), \(time)")
        let today = calendar.startOfDay(for: .now)
        #expect(today.soon == today.formatted(date: .omitted, time: .shortened))
    }
}
