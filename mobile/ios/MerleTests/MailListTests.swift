import Foundation
import SwiftUI
import Synchronization
import Testing

@testable import Merle

@MainActor
struct MailListTests {
    private func list() async throws -> MailList { try await samples(10_000) }

    private func thread(_ list: MailList, from name: String) async throws -> ThreadSummary {
        await list.show(0)
        return try #require(list.rows.values.first { $0.person.name.hasPrefix(name) })
    }

    private func reader(_ list: MailList, from name: String) async throws -> Reader {
        let reader = Reader(
            thread: try await thread(list, from: name).id,
            folder: try #require(list.folder),
            mail: list.mail
        )
        await reader.load()
        #expect(reader.failure == nil)
        return reader
    }

    @Test func daysHeadTheirConversations() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .gmt
        let noon = Date(timeIntervalSince1970: 1_800_014_400 - 1_800_014_400.truncatingRemainder(dividingBy: 86_400) + 43_200)
        let listed = [(1, 0.0), (2, 3_600), (3, 86_400)].map { Listed(id: $0.0, folder: 1, date: noon.addingTimeInterval(-$0.1)) }
        let lines = MailList.Line.lines(of: listed + [Listed(id: 4, folder: 1, date: nil)], in: calendar)
        let day = noon.addingTimeInterval(-43_200)
        let thread = { MailList.Line.ID.thread(Chosen(folder: 1, thread: $0)) }
        #expect(lines.map(\.id) == [.day(day), thread(1), thread(2), .day(day.addingTimeInterval(-86_400)), thread(3), thread(4)])
        #expect(lines.map(\.position) == Array(0..<6))
    }

    @Test func rowsFarFromTheScreenAreLetGo() async throws {
        let list = try await list()
        #expect(list.lines.count > 1_000)
        let first = try await thread(list, from: "Inès")
        #expect(first.unread && first.encrypted)
        for position in stride(from: 0, to: 1_000, by: MailList.page) { await list.show(position) }
        #expect(list.rows[list.chosen(first.id)] == nil)
        #expect(list.rows.count <= 2 * MailList.kept)
        let held = Set(list.rows.keys)
        await list.refresh()
        #expect(Set(list.rows.keys) == held)
    }

    @Test func onlyTheRowsOnScreenAreBuilt() async throws {
        let list = try await list()
        #expect(list.lines.count > 9_000)
        let scene = try #require(UIApplication.shared.connectedScenes.first as? UIWindowScene)
        let before = footprint()
        let window = UIWindow(windowScene: scene)
        window.rootViewController = UIHostingController(rootView: MailListView(list: list, session: Session(), open: { _ in }, compose: {}, openDraft: { _ in }, openFound: { _ in }, openTabs: {}, openSettings: {}))
        window.isHidden = false
        try await until { !list.rows.isEmpty }
        try await Task.sleep(for: .seconds(2))
        #expect(footprint() - before < 40_000_000)
        window.isHidden = true
    }

    /// A first sync tells how far it is thousands of times.
    @Test func whatASyncTellsDoesNotLayTheListOutAnew() async throws {
        let (session, list) = try await samplesInASession()
        let view = MailListView(list: list, session: session, open: { _ in }, compose: {}, openDraft: { _ in }, openFound: { _ in }, openTabs: {}, openSettings: {})
        let isLaidOutAnew = Mutex(false)
        withObservationTracking { _ = view.body } onChange: { isLaidOutAnew.withLock { $0 = true } }
        session.hear(.inbox(stored: 200, total: 5_040))
        #expect(session.link.progress != nil && !isLaidOutAnew.withLock { $0 })
    }

    private func footprint() -> Int64 {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let read = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return read == KERN_SUCCESS ? Int64(info.phys_footprint) : .max / 2
    }

    @Test func anEncryptedEmailOpensCheckedAndIsThenRead() async throws {
        let list = try await list()
        let before = try #require(list.folder?.unread)
        let reader = try await reader(list, from: "Inès")
        let message = try #require(reader.newest)
        guard case .text(let paragraphs) = message.body else {
            Issue.record("not decrypted: \(message.body)")
            return
        }
        #expect(paragraphs.contains { $0.contains("Madame Roy") })
        #expect(message.protection?.line == "Encrypted · Signed by ines@example.org · Subject not signed")
        #expect(message.protection?.tone == .unchecked)
        #expect(message.protection?.key?.state == .checked)
        await list.refresh()
        #expect(list.folder?.unread == before - 1)
        #expect(list.rows[reader.chosen]?.unread == false)
    }

    @Test func aKeyMarkedAsCheckedChangesTheLine() async throws {
        let list = try await list()
        let reader = try await reader(list, from: "Carol")
        let protection = try #require(reader.newest?.protection)
        #expect(protection.reviewKey)
        await reader.decide(.checked, on: try #require(protection.key))
        #expect(reader.failure == nil)
        #expect(reader.newest?.protection?.reviewKey == false)
        #expect(reader.newest?.protection?.key?.state == .checked)
    }

    @Test func aKeyThatChangedIsNotCheckedAndTheReaderSaysWhy() async throws {
        let list = try await list()
        let reader = try await reader(list, from: "Carol")
        var key = try #require(reader.newest?.protection?.key)
        key.fingerprint = String(key.fingerprint.reversed())
        await reader.decide(.checked, on: key)
        #expect(reader.failure == "They sent a different key since. Compare the new one.")
        #expect(reader.newest?.protection?.reviewKey == true)
    }

    @Test func imagesOfAnEmailWaitUntilTheyAreAskedFor() async throws {
        let list = try await list()
        let reader = try await open("Two proofs of the winter poster", in: list)
        #expect(reader.newest?.images == .blocked)
        await reader.loadImages(of: try #require(reader.newest))
        #expect(reader.newest?.images == .loaded)
        #expect(try await open("Two proofs of the winter poster", in: list).newest?.images == .blocked)
        await reader.alwaysLoadImages(of: try #require(reader.newest))
        #expect(try await open("Two proofs of the winter poster", in: list).newest?.images == .loaded)
    }

    @Test func anEmailWithoutItsTextStaysUnread() async throws {
        let list = try await list()
        let (thread, folder) = (try await thread(list, from: "Jonas").id, try #require(list.folder))
        let message = try #require(try await list.mail.conversation(thread, in: folder).messages.last)
        try await list.mail.mark(message, read: false)
        let reader = Reader(thread: thread, folder: folder, mail: list.mail)
        await reader.load()
        #expect(reader.newest?.body == .notDownloaded)
        // The sample mail came without a password.
        #expect(reader.failure == "This phone no longer has the password of bea@example.org.")
        #expect(reader.fetching.isEmpty)
        #expect(try await list.mail.conversation(thread, in: folder).messages.last?.unread == true)
    }

    @Test func anEmailWhoseTextComesAfterTheReaderLeftStaysUnread() async throws {
        let list = try await list()
        let reader = Reader(thread: try await thread(list, from: "Inès").id, folder: try #require(list.folder), mail: list.mail)
        reader.isShown = false
        await reader.load()
        #expect(reader.newest != nil)
        await list.refresh()
        #expect(list.rows[reader.chosen]?.unread == true)
    }

    @Test func markingUnreadLeavesTheConversationUnreadInItsFolder() async throws {
        let list = try await list()
        let reader = try await reader(list, from: "Nora")
        await list.refresh()
        #expect(list.rows[reader.chosen]?.unread == false)
        await reader.markUnread()
        await list.refresh()
        #expect(list.rows[reader.chosen]?.unread == true)
    }

    @Test func earlierEmailsAreFoldedUntilAskedFor() async throws {
        let list = try await list()
        let reader = try await reader(list, from: "Nora")
        #expect(reader.conversation?.messages.count == 6)
        #expect(reader.parts.count == 4)
        #expect(reader.parts[1] == .more(3))
        reader.showAll()
        #expect(reader.parts.count == 6)
    }

    @Test func anArchivedConversationComesBackWithUndo() async throws {
        let list = try await list()
        let marek = try await thread(list, from: "Marek").id
        await list.act(.archive, on: [list.chosen(marek)])
        #expect(!list.lists(list.chosen(marek)))
        await list.undo(try #require(list.toast))
        #expect(list.toast == nil)
        #expect(list.lists(list.chosen(marek)))
    }

    @Test func onlyAddressesOfTheWebAndMailBecomeLinks() {
        let links = PlainText.linked("See https://example.org/a or file:///etc/passwd").runs.compactMap(\.link)
        #expect(links == [URL(string: "https://example.org/a")!])
    }

    @Test func whatIsDoneInAReaderIsDoneInItsOwnFolder() async throws {
        let list = try await list()
        let marek = list.chosen(try await thread(list, from: "Marek").id)
        await list.choose(try #require(list.folders.first { $0.role == .archive }))
        await list.act(.trash, on: [marek])
        await list.choose(try #require(list.folders.first { $0.role == .trash }))
        #expect(list.lists(list.chosen(marek.thread)))
    }

    @Test func anotherMailboxShowsItsOwnMail() async throws {
        let list = try await list()
        let marek = try await thread(list, from: "Marek").id
        await list.choose(try #require(list.folders.first { $0.role == .sent }))
        #expect(list.folder?.role == .sent)
        #expect(list.rows.isEmpty)
        #expect(!list.lists(list.chosen(marek)))
    }
}
