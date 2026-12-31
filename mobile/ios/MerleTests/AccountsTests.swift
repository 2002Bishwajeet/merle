import Foundation
import Testing

@testable import Merle

/// The samples beside an account of mobile/fake-mail-server.py.
@MainActor
struct AccountsTests {
    private func rows(of account: UInt64, in list: MailList) -> [Chosen] {
        let folders = Set(list.folders.filter { $0.account == account }.map(\.id))
        return list.lines.compactMap(\.id.thread).filter { folders.contains($0.folder) }
    }

    @Test func everyInboxIsShownTogetherAndEachAlone() async throws {
        let list = try await twoAccounts()
        let (bea, other) = (list.accounts[0], list.accounts[1])
        #expect(list.showsAll && list.whose == "All accounts" && list.isInbox && list.title == "Inbox")
        #expect(!rows(of: bea.id, in: list).isEmpty && rows(of: other.id, in: list).count == 1)
        #expect(list.unread(of: nil) == list.unread(of: bea.id) + list.unread(of: other.id) && list.unread(of: other.id) == 1)
        #expect(list.statusOfWhose.hasPrefix("All accounts, \(list.unread(of: nil)) unread"))
        #expect(list.account == bea, "new mail is from the first")

        await list.openInbox(of: other.id)
        #expect(!list.showsAll && list.whose == other.person.email && list.account == other && list.shown == [other])
        #expect(list.lines.compactMap(\.id.thread) == rows(of: other.id, in: list))
        #expect(list.statusOfWhose.hasPrefix("\(other.person.email), 1 unread"))

        await list.openInbox(of: nil)
        #expect(list.showsAll)
        await list.choose(try #require(list.folders.first { $0.role == .archive }))
        #expect(!list.showsAll && list.whose == bea.person.email)
    }

    @Test func whatIsDoneWithTheMailOfAllGoesToEachFolderOfItsOwn() async throws {
        let list = try await twoAccounts()
        let (bea, other) = (try #require(rows(of: list.accounts[0].id, in: list).first), try #require(rows(of: list.accounts[1].id, in: list).first))
        #expect(bea.folder != other.folder)
        await list.act(.read(read: true), on: [bea, other])
        #expect(list.toast?.text == "2 marked as read" && list.toast?.canUndo(at: .now) == true)
        #expect(try await list.mail.rows([bea, other]).values.map(\.unread) == [false, false])
        await list.undo(try #require(list.toast))
        #expect(try await list.mail.rows([other])[other]?.unread == true)

        // There is no folder that both could go to, but each Inbox has the tabs.
        #expect(list.movable([bea, other]).folders.isEmpty && list.movable([bea, other]).tabs == list.tabs)
        let folders = list.movable([bea]).folders
        #expect(!folders.isEmpty && folders.allSatisfy { $0.account == list.accounts[0].id })

        // The fake server's account has no Archive yet, so nothing here could bring its mail back.
        await list.act(.archive, on: [bea, other])
        #expect(list.toast?.text == "2 archived" && list.toast?.canUndo(at: .now) == false)
        #expect(!list.lists(bea) && !list.lists(other))
    }

    @Test func whatIsSnoozedIsShownWithTheMailOfItsAccount() async throws {
        let list = try await twoAccounts()
        let bea = try #require(rows(of: list.accounts[0].id, in: list).first)
        try await list.snooze([bea], until: .now.addingTimeInterval(3_600))
        await list.open(.snoozed)
        #expect(list.snoozed.map(\.chosen) == [bea] && list.statusOfWhose == "All accounts, 1 waiting")
        await list.openInbox(of: list.accounts[1].id)
        #expect(list.snoozedCount == 0)
        await list.openInbox(of: list.accounts[0].id)
        #expect(list.snoozedCount == 1)
    }

    @Test func anotherAccountIsAddedOverTheMailAndThenShown() async throws {
        let (session, list) = try await samplesInASession()
        session.isOnScreen(true)
        defer { session.isOnScreen(false) }
        #expect(list.whose == nil && !list.showsAll, "there is one")
        session.addAccount()
        #expect(session.adding?.isAdding == true)
        let id = try await list.mail.signIn(toFake: "added")
        try await session.added(id)
        #expect(list.accounts.count == 2 && list.account.id == id && list.whose?.hasPrefix("added") == true)
        try await until { session.link(of: id) == .inStep }
        #expect(session.link(of: list.accounts[0].id) != .inStep, "each has a sync of its own")
        await list.refresh()
        #expect(rows(of: id, in: list).count == 1)
    }

    /// What stops one account doesn't keep the mail of the other here.
    @Test func sendingHasStoppedOnlyOnceNoAccountCanSend() async throws {
        let mail = try await twoAccounts().mail
        let session = Session { mail }
        await session.load()
        let accounts = try #require(session.shownList).accounts.map(\.id)
        session.hear(.ended(reason: "no"), of: accounts[0])
        #expect(session.stopped == nil)
        session.hear(.ended(reason: "broken"), of: accounts[1])
        #expect(session.stopped == "no")
        session.hear(.waiting(reason: "no network"), of: accounts[1])
        #expect(session.stopped == nil, "it tries again by itself")
    }
}
