import Foundation
import Testing

@testable import Merle

/// Doing something with many conversations at once.
@MainActor
struct SelectingTests {
    private func folder(_ role: FolderRole, of list: MailList) throws -> Folder { try #require(list.folders.first { $0.role == role }) }

    private func listed(_ list: MailList) -> [Chosen] { list.lines.compactMap(\.id.thread) }

    @Test func holdingARowSelectsItAndATapAddsOrTakesAway() async throws {
        let list = try await samples()
        let rows = listed(list)
        #expect(!list.isSelecting)
        list.select(rows[0])
        list.toggle(rows[1])
        #expect(list.isSelecting && list.selected == [rows[0], rows[1]] && list.title == "2 selected")
        list.toggle(rows[0])
        #expect(list.selected == [rows[1]])
        list.toggle(rows[1])
        #expect(!list.isSelecting && list.title == "Inbox", "nothing is left to do something with")
    }

    @Test(arguments: [
        (ListAction.archive, "200 archived"), (.trash, "200 moved to Trash"), (.junk, "200 moved to Junk"), (.file(tab: "promotions"), "200 moved to Promotions"),
    ])
    func twoHundredRowsLeaveAtOnceAndComeBackWithOneUndo(_ action: ListAction, _ words: String) async throws {
        let list = try await samples(10_000)
        let before = listed(list)
        list.selected = Set(before.prefix(200))
        let chosen = Array(list.selected)
        #expect(list.rows.isEmpty, "rows aren't needed for it")
        await list.act(action, on: chosen)
        #expect(list.toast?.text == words && list.toast?.canUndo(at: .now) == true)
        #expect(!list.isSelecting, "selecting ends once it is done")
        #expect(listed(list) == Array(before.dropFirst(200)))
        await list.undo(try #require(list.toast))
        #expect(listed(list) == before && list.toast == nil)
    }

    @Test func twoHundredRowsAreMovedSnoozedMarkedAndStarred() async throws {
        let list = try await samples(1_000)
        let before = listed(list)
        let chosen = Array(before.prefix(200))
        let there = { (role: FolderRole) in try await list.mail.lines(of: try folder(role, of: list), tab: nil).count { $0.id.thread != nil } }
        let archived = try await there(.archive)
        await list.act(.move(to: try folder(.archive, of: list).id), on: chosen)
        #expect(list.toast?.text == "200 moved to Archive")
        #expect(try await there(.archive) == archived + 200)
        await list.undo(try #require(list.toast))
        #expect(try await there(.archive) == archived)

        let time = try #require(await SnoozeTime.toCome().last).at
        try await list.snooze(chosen, until: time)
        #expect(list.toast?.text == "200 snoozed until \(time.inSentence)" && list.snoozed.count == 200)
        await list.undo(try #require(list.toast))
        #expect(list.snoozed.isEmpty && listed(list) == before)

        for (action, words) in [(ListAction.read(read: false), "200 marked as unread"), (.read(read: true), "200 marked as read"), (.star(starred: true), "200 starred")] {
            list.selected = Set(chosen)
            await list.act(action, on: chosen)
            #expect(list.toast?.text == words && !list.isSelecting)
        }
        let rows = try await list.mail.rows(chosen)
        #expect(rows.count == 200 && rows.values.allSatisfy { $0.starred && !$0.unread })
        #expect(!list.hasUnread(rows.keys.filter { list.rows[$0] != nil }))
        await list.undo(try #require(list.toast))
        #expect(try await list.mail.rows(chosen).values.count(where: \.starred) < 10)
    }

    @Test func allOfAMailboxAreSelectedWithoutTheirRows() async throws {
        let list = try await samples(10_000)
        await list.show(0)
        list.selectAll()
        #expect(list.selected.count == listed(list).count && list.selected.count > 9_000)
        #expect(list.rows.count <= 2 * MailList.kept)
    }

    @Test func leavingTheMailboxOrTheTabEndsSelecting() async throws {
        let list = try await samples()
        let tab = try #require(list.tabs.last)
        let archive = try folder(.archive, of: list)
        for leave in [{ await list.choose(tab) }, { await list.choose(archive) }, { await list.open(.snoozed) }, { await list.openInbox(of: list.scope) }] {
            if list.place != .mail || list.folder?.role != .inbox { await list.openInbox(of: list.scope) }
            await list.choose(try #require(list.tabs.first))
            list.select(try #require(listed(list).first))
            await leave()
            #expect(!list.isSelecting)
        }
    }

    @Test func whatLeftTheListIsNoLongerSelected() async throws {
        let list = try await samples()
        let rows = listed(list)
        list.selected = Set(rows.prefix(3))
        // As when a sync finds it moved elsewhere.
        _ = try await list.mail.act(.archive, on: [rows[1]])
        #expect(list.selected.count == 3)
        await list.refresh()
        #expect(list.selected == [rows[0], rows[2]])
    }

    @Test func whatIsRefusedStaysSelected() async throws {
        let list = try await samples()
        await list.choose(try folder(.junk, of: list))
        let row = try #require(listed(list).first)
        list.select(row)
        await list.act(.junk, on: [row])
        #expect(list.toast != nil && list.toast?.canUndo(at: .now) == false)
        #expect(list.selected == [row])
    }

    @Test func onlyWhatTheMailboxAllowsIsOffered() async throws {
        let list = try await samples()
        let row = try #require(listed(list).first)
        #expect([RowAction.archive, .delete, .snooze, .move, .read, .star].allSatisfy { list.can($0, [row]) } && !list.can(.nothing, [row]))
        #expect(list.canJunk([row]) && !list.canUnjunk([row]))
        let places = list.movable([row])
        #expect(places.tabs == list.tabs && !places.folders.contains { $0.role == .inbox } && places.folders.contains { $0.role == .archive })

        func expect(_ role: FolderRole, _ expected: [RowAction], junk: Bool, notJunk: Bool) async throws {
            await list.choose(try folder(role, of: list))
            let row = try #require(listed(list).first, "\(role) is empty")
            #expect(RowAction.allCases.filter { list.can($0, [row]) } == expected, "\(role)")
            #expect(list.canJunk([row]) == junk && list.canUnjunk([row]) == notJunk)
            #expect(list.movable([row]).tabs.isEmpty)
        }
        try await expect(.junk, [.delete, .move, .read, .star], junk: false, notJunk: true)
        try await expect(.drafts, [.delete, .read, .star], junk: false, notJunk: false)
    }

    @Test func whatAnActionIsCalledFollowsTheRows() async throws {
        let list = try await samples()
        await list.show(0)
        let unread = try #require(list.rows.first { $0.value.unread }?.key)
        let read = try #require(list.rows.first { !$0.value.unread && !$0.value.starred }?.key)
        #expect(list.title(of: .read, for: [unread, read]) == "Mark read" && list.title(of: .read, for: [read]) == "Mark unread")
        #expect(list.title(of: .star, for: [read]) == "Star")
        list.perform(.star, on: [read])
        try await until { list.toast?.text == "Starred" && list.rows[read]?.starred == true }
        #expect(list.title(of: .star, for: [read]) == "Remove star")
        list.perform(.read, on: [read])
        try await until { list.toast?.text == "Marked as unread" }
    }

    @Test func snoozingAndMovingAskFirst() async throws {
        let list = try await samples()
        let row = try #require(listed(list).first)
        for action in [RowAction.snooze, .move] {
            list.perform(action, on: [row])
            #expect(list.asked?.action == action && list.asked?.chosen == [row] && list.toast == nil)
        }
    }

    @Test func aSwipeDoesWhatItDidUntilAnotherIsChosen() {
        // The app reads its own preferences, which a test host shares.
        let standard = UserDefaults.standard
        #expect(standard.string(forKey: "swipeLeading") == nil && standard.string(forKey: "swipeTrailing") == nil)
        #expect(Swipes().leading == .nothing && Swipes().trailing == .archive)
        standard.set("snooze", forKey: "swipeTrailing")
        defer { standard.removeObject(forKey: "swipeTrailing") }
        #expect(Swipes().trailing == .snooze)
    }
}
