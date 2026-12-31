import Foundation
import Observation
import Testing

@testable import Merle

@MainActor
struct TabsTests {
    private func tabs() async throws -> (InboxTabs, MailList) {
        let list = try await samples()
        let tabs = InboxTabs(list: list)
        await tabs.load()
        return (tabs, list)
    }

    /// A tab of the user's own, called Choir.
    private func choir(_ list: MailList) async throws -> TabEditor {
        let editor = TabEditor(try await list.mail.addTab("Choir"), list: list)
        await editor.load()
        #expect(editor.settings?.own == true && editor.settings?.rules == [])
        return editor
    }

    // MARK: All of them

    @Test func theyAreMovedButNeverAbovePrimary() async throws {
        let (tabs, list) = try await tabs()
        let names = tabs.all.map(\.name)
        #expect(names == ["Primary", "Updates", "Promotions", "Social", "Forums"])
        let (updates, forums) = (tabs.all[1].id, tabs.all[4].id)
        #expect(await tabs.move(forums, by: -1) == "Forums, 4 of 5")
        #expect(tabs.all.map(\.name) == ["Primary", "Updates", "Promotions", "Forums", "Social"])
        #expect(list.tabs.map(\.name) == tabs.all.filter { !$0.hidden }.map(\.name), "the strip follows")
        #expect(await tabs.move(updates, to: 0) == nil)
        #expect(await tabs.move("primary", to: 3) == nil)
        #expect(tabs.all.map(\.name).prefix(2) == ["Primary", "Updates"] && list.toast == nil)
        #expect(await tabs.move(updates, to: 9) == "Updates, 5 of 5")
        #expect(try await list.mail.tabSettings().map(\.name) == ["Primary", "Promotions", "Forums", "Social", "Updates"])

        #expect(!tabs.canMove("primary", by: 1) && !tabs.canMove(tabs.all[1].id, by: -1) && !tabs.canMove(updates, by: 1))
        #expect(tabs.canMove(tabs.all[1].id, by: 1) && tabs.canMove(updates, by: -1))
    }

    @Test func aMoveThatFailsIsNotSaidToBeDone() async throws {
        let (tabs, list) = try await tabs()
        let id = try await tabs.add("Choir")
        await tabs.load()
        _ = try await list.mail.deleteTab(id)
        #expect(await tabs.move(id, by: 1) == nil)
        #expect(list.toast?.text == "That tab was deleted.")
    }

    @Test func aHiddenTabLeavesTheStripAndComesBack() async throws {
        let (tabs, list) = try await tabs()
        let updates = tabs.all[1]
        await tabs.hide(updates, true)
        #expect(tabs.all[1].hidden && !list.tabs.contains { $0.id == updates.id })
        #expect(tabs.all[0].conversations > updates.conversations, "its mail is in Primary")
        await tabs.hide(updates, false)
        #expect(!tabs.all[1].hidden && list.tabs.contains { $0.id == updates.id })
    }

    @Test func aNewTabIsRightUnderPrimaryAndItsNameIsItsOwn() async throws {
        let (tabs, list) = try await tabs()
        let id = try await tabs.add("Choir")
        await tabs.load()
        #expect(tabs.all[1].id == id && tabs.all[1].takes == "What you move here" && list.tabs[1].name == "Choir")
        #expect(await #expect(throws: MailError.self) { try await tabs.add("Updates") }?.words == "There is a tab called Updates already.")
        let editor = TabEditor(id, list: list)
        try await editor.rename(to: "Chorus")
        #expect(editor.settings?.name == "Chorus" && list.tabs[1].name == "Chorus")
        await #expect(throws: MailError.self) { try await editor.rename(to: " ") }
    }

    @Test func whatATabTakesIsSaidInWords() {
        func tab(_ rules: [MailRule]) -> String {
            TabSettings(id: "own-1", name: "Choir", hidden: false, learns: true, own: true, rules: rules, conversations: 0).takes
        }
        let (theo, list) = (MailRule.from(address: "theo@example.org", name: "Théo"), MailRule.list(list: "choeur.example.org"))
        #expect(tab([theo, .from(address: "example.net", name: nil), .subject(words: "score"), .subject(words: "rehearsal"), list]) == "2 senders, 2 words, a mailing list")
        #expect(tab([list, list]) == "2 mailing lists" && tab([theo]) == "A sender")
        #expect(theo.person?.name == "Théo" && theo.person?.initial == "T" && theo.words == "Théo")
        #expect(MailRule.from(address: "example.net", name: nil).person == nil)
    }

    // MARK: One of them

    @Test func theCountFollowsWhatIsTypedAndKept() async throws {
        let list = try await samples()
        let editor = try await choir(list)
        try await until { editor.belonging == 0 }
        editor.typed[.from] = "nora@example.org"
        try await until { editor.belonging == 1 }
        #expect(editor.settings?.rules == [], "it is only typed")
        await editor.add(to: .from)
        #expect(editor.settings?.rules == [.from(address: "nora@example.org", name: "Nora Lindqvist")] && editor.typed[.from] == nil)
        editor.typed[.subject] = "invoice"
        try await until { editor.belonging == 2 }
        editor.typed[.subject] = ""
        try await until { editor.belonging == 1 }
        await editor.remove(try #require(editor.settings?.rules.first))
        #expect(editor.settings?.rules == [])
        try await until { editor.belonging == 0 }
    }

    @Test func anOlderCountNeverShowsAfterMoreIsTyped() async throws {
        let list = try await samples()
        let editor = try await choir(list)
        try await until { editor.belonging == 0 }
        let ask = editor.ask
        var older: CheckedContinuation<Void, Never>?
        editor.ask = { rules in
            let count = try await ask(rules)
            if rules == [.from(address: "example.org", name: nil)] { await withCheckedContinuation { older = $0 } } else { older?.resume() }
            return count
        }
        editor.typed[.from] = "example.org"
        try await until { older != nil }
        editor.typed[.from] = "nora@example.org"
        let changes = Changes(of: editor)
        try await until { editor.belonging == 1 }
        #expect(changes.count == 1)
    }

    /// How often the count changes, however short it shows.
    @MainActor private final class Changes {
        private(set) var count = 0

        init(of editor: TabEditor) { watch(editor) }

        private func watch(_ editor: TabEditor) {
            withObservationTracking { _ = editor.belonging } onChange: {
                MainActor.assumeIsolated {
                    self.count += 1
                    self.watch(editor)
                }
            }
        }
    }

    @Test func aRuleThatCanFindNothingStaysToBeCorrected() async throws {
        let list = try await samples()
        let editor = try await choir(list)
        editor.typed[.subject] = "?!"
        await editor.add(to: .subject)
        #expect(editor.refusals[.subject] == #"No message can be found by "?!"."# && editor.typed[.subject] == "?!")
        #expect(editor.settings?.rules == [])
        editor.typed[.subject] = "score"
        #expect(editor.refusals.isEmpty)
    }

    /// As when the cross of a rule is tapped with another still typed.
    @Test func whatIsTypedIsKeptBesideARemoval() async throws {
        let list = try await samples()
        let editor = try await choir(list)
        editor.typed[.subject] = "score"
        await editor.add(to: .subject)
        editor.typed[.subject] = "rehearsal"
        let adding = Task.immediate { await editor.add(to: .subject) }
        await editor.remove(.subject(words: "score"))
        await adding.value
        #expect(editor.settings?.rules == [.subject(words: "rehearsal")])
    }

    @Test func learningIsKept() async throws {
        let list = try await samples()
        let editor = try await choir(list)
        #expect(editor.settings?.learns == true)
        await editor.learn(false)
        #expect(try await list.mail.tabSettings().first { $0.id == editor.id }?.learns == false)
    }

    @Test func aDeletedTabComesBackWithItsRules() async throws {
        let list = try await samples()
        let editor = try await choir(list)
        editor.typed[.list] = "choeur.example.org"
        await editor.add(to: .list)
        await editor.delete()
        #expect(list.toast?.text == "“Choir” deleted" && !list.tabs.contains { $0.id == editor.id })
        let toast = try #require(list.toast)
        async let first: Void = list.undo(toast)
        async let second: Void = list.undo(toast)
        _ = await (first, second)
        #expect(list.toast == nil && list.tabs.count { $0.id == editor.id } == 1)
        #expect(try await list.mail.tabSettings().first { $0.id == editor.id }?.rules == [.list(list: "choeur.example.org")])
    }
}
