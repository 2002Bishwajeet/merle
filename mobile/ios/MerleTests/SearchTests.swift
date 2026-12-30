import Foundation
import Testing

@testable import Merle

@MainActor
struct SearchTests {
    /// A list with `count` made-up conversations, whose server can't be asked: no password came with them.
    private func samples(_ count: UInt32 = 50) async throws -> MailList {
        let mail = try Mail.forTests()
        try await mail.addSamples(count)
        let list = MailList(mail: mail, account: try #require(try await mail.accounts().first))
        await list.refresh()
        return list
    }

    /// Signed in to mobile/fake-mail-server.py, which scripts/mobile-ios.sh runs, with the one email of its inbox here.
    private func signedIn(as name: String = "search", store: String = UUID().uuidString) async throws -> MailList {
        let mail = try Mail.forTests(name: store)
        let address = "\(name)-\(UUID().uuidString)@merle.invalid"
        let servers = Servers(
            imapHost: "127.0.0.1", imapPort: 31994, username: address,
            smtpHost: "127.0.0.1", smtpPort: 31466, smtpStarttls: true, smtpUsername: address
        )
        _ = try await mail.signIn(email: address, password: "right-password", servers: servers)
        let list = MailList(mail: mail, account: try #require(try await mail.accounts().first))
        try await sync(list)
        #expect(list.lines.count > 0)
        return list
    }

    private func sync(_ list: MailList) async throws {
        var isInStep = false
        let syncing = Task { try await list.mail.sync(list.account.id) { if $0 == .inStep { isInStep = true } } }
        try await until { isInStep }
        syncing.cancel()
        try await syncing.value
        await list.refresh()
    }

    /// Types `text`, and waits for what the phone has.
    private func find(_ text: String, in search: Search) async throws -> Found {
        search.text = text
        try await until { search.found?.text == text }
        return try #require(search.found)
    }

    /// Keeps the store busy for `seconds`, from when this returns.
    private func hold(_ mail: Mail, for seconds: TimeInterval) async -> Task<Void, Never> {
        let (begun, beginning) = AsyncStream.makeStream(of: Void.self)
        let held = Task { await mail.hold(for: seconds) { beginning.finish() } }
        for await _ in begun {}
        return held
    }

    private func until(_ holds: () -> Bool) async throws {
        for _ in 0..<500 where !holds() { try await Task.sleep(for: .milliseconds(20)) }
        try #require(holds())
    }

    // MARK: What is typed

    @Test func whatThePhoneHasComesAsItIsTyped() async throws {
        let search = try await samples().search
        for end in 1...6 {
            search.text = String("lisbon".prefix(end))
            try await Task.sleep(for: .milliseconds(20))
            #expect(search.found == nil, "it searched before the typing rested")
        }
        try await until { search.found != nil }
        let found = try #require(search.found)
        #expect(found.text == "lisbon")
        #expect(found.ids.count == 6 && found.counts == ["6 messages on this iPhone"])
        await found.show(found.ids[0])
        #expect(found.rows[found.ids[0]]?.sender.name == "Nora Lindqvist")
        // A space at its end searches for nothing else, so nothing found is lost.
        search.text = "lisbon "
        await search.submit()
        #expect(search.found === found)
    }

    @Test func anAnswerThatComesAfterTheTextChangedIsIgnored() async throws {
        let list = try await samples()
        let search = list.search
        let held = await hold(list.mail, for: 1)
        search.text = "lisbon"
        // Its search waits behind what holds the store up.
        try await Task.sleep(for: Search.pause + .milliseconds(200))
        search.text = ""
        await held.value
        try await Task.sleep(for: .milliseconds(200))
        #expect(search.found == nil)
    }

    @Test func anotherSearchStopsTheOneAServerStillWorksOn() async throws {
        let search = try await signedIn().search
        let slow = try await find("slowly", in: search)
        try await until { !slow.asking.isEmpty }
        let found = try await find("engine", in: search)
        try await Task.sleep(for: .milliseconds(500))
        #expect(slow.asking.isEmpty, "the old search still waits for its server")
        try await until { found.isAnswered }
        #expect(search.found === found)
        #expect(found.ids.count == 26)
    }

    @Test func leavingStopsTheSearchAndForgetsWhatWasTyped() async throws {
        let search = try await signedIn().search
        search.isOpen = true
        search.scope = .folder
        let slow = try await find("slowly", in: search)
        try await until { !slow.asking.isEmpty }
        search.isOpen = false
        #expect(search.found == nil && search.text.isEmpty && search.scope == .everywhere)
        try await Task.sleep(for: .milliseconds(500))
        #expect(slow.asking.isEmpty, "the search left still waits for its server")
    }

    // MARK: The server

    @Test func whatTheServerAddsComesBelowAndMovesNothing() async throws {
        let search = try await signedIn().search
        let found = try await find("engine", in: search)
        let before = found.ids
        #expect(before.count == 1)
        await found.show(before[0])
        let row = found.rows[before[0]]
        #expect(row?.subject == "The engine is ready")
        #expect(found.isSearching && !found.isAnswered)

        try await until { found.isAnswered }
        #expect(found.ids.count == 26 && Array(found.ids.prefix(1)) == before)
        #expect(found.rows[before[0]] == row)
        #expect(found.counts == ["1 message on this iPhone", "25 messages from the server"])

        // Far from the end it isn't asked again, near it it is.
        await found.show(before[0])
        #expect(found.asking.isEmpty)
        let first = found.ids
        await found.show(try #require(first.last))
        #expect(!found.asking.isEmpty)
        try await until { found.asking.isEmpty }
        #expect(found.ids.count == 40 && Array(found.ids.prefix(26)) == first)
        #expect(found.results.unfinished.isEmpty)
        #expect(found.outcome == ["The server has no more matches."])
        await found.show(try #require(found.ids.last))
        #expect(found.asking.isEmpty)
    }

    @Test func aServerThatCannotBeAskedSaysSoKeepsWhatWasFoundAndCanBeAskedAgain() async throws {
        let store = UUID().uuidString
        let list = try await signedIn(store: store)
        let passwords = Mail.passwords(of: store)
        try passwords.remove(list.account.id)
        let found = try await find("engine", in: list.search)
        try await until { !found.refusals.isEmpty }
        #expect(found.ids.count == 1 && !found.isSearching)
        #expect(found.outcome.first == "Only mail on this iPhone was searched.")
        #expect(found.outcome.last?.contains("password") == true)
        // Not by itself, however often the end of the list is seen.
        await found.show(found.ids[0])
        #expect(found.asking.isEmpty)

        try passwords.save("right-password", for: list.account.id)
        found.askAgain()
        #expect(found.isSearching)
        try await until { found.isAnswered }
        #expect(found.ids.count == 26 && found.refusals.isEmpty)
    }

    @Test func anEmailOnlyTheServerHasOpensOnceItsFolderIsHere() async throws {
        let list = try await signedIn(as: "later")
        let found = try await find("engine", in: list.search)
        try await until { found.isAnswered }
        await found.show(try #require(found.ids.last))
        try await until { found.ids.count == 40 }
        let id = try #require(found.ids.last)
        await found.show(id)
        #expect(found.rows[id]?.subject == "The engine, letter 2")
        #expect(found.rows[id]?.opens == nil)
        try await sync(list)
        let opens = try #require(found.rows[id]?.opens)
        let conversation = try await list.mail.conversation(opens.thread, in: try #require(list.folder))
        #expect(conversation.messages.contains { $0.id == opens.message })
        #expect(found.rows[found.ids[found.ids.count - 2]]?.opens == nil)
    }

    // MARK: Nothing found

    @Test func nothingIsFoundOnlyOnceTheServerHasNothingEither() async throws {
        let search = try await signedIn().search
        search.scope = .folder
        let found = try await find("zeppelin", in: search)
        #expect(found.ids.isEmpty && found.isSearching)
        try await until { !found.isSearching }
        #expect(found.nothing == "Nothing for “zeppelin”")
        #expect(found.outcome == ["The server has nothing for it either."])

        let unasked = try await find("zeppelin", in: samples().search)
        try await until { !unasked.isSearching }
        #expect(unasked.nothing == "Nothing on this iPhone for “zeppelin”")
        #expect(unasked.outcome.first == "Only mail on this iPhone was searched.")
    }

    @Test func oneFolderOrEveryFolderIsSearched() async throws {
        let list = try await samples()
        let search = list.search
        let everywhere = try await find("parcel fee", in: search)
        #expect(everywhere.folder == nil && everywhere.ids.count == 1)
        search.scope = .folder
        try await until { search.found !== everywhere }
        #expect(search.found?.folder == list.folder?.id && search.found?.ids.isEmpty == true)
        await list.choose(try #require(list.folders.first { $0.role == .junk }))
        search.text = "parcel"
        try await until { search.found?.text == "parcel" }
        #expect(search.found?.folder == list.folder?.id && search.found?.ids.count == 1)
    }

    @Test func wordsNoEmailHasTogetherAreSaidToBeSearchedOneByOne() async throws {
        let search = try await samples().search
        let either = try await find("lease rehearsal", in: search)
        #expect(either.counts.last == "No message on this iPhone has all of these words. Showing messages with any of them.")
        let together = try await find("lisbon march", in: search)
        #expect(together.counts == ["6 messages on this iPhone"])
    }

    // MARK: Rows

    @Test func rowsFarFromTheScreenAreLetGo() async throws {
        let list = try await samples(3_000)
        let found = try await find("saturday", in: list.search)
        #expect(found.ids.count > 400)
        for position in stride(from: 0, to: found.ids.count, by: 10) { await found.show(found.ids[position]) }
        #expect(found.rows[found.ids[0]] == nil)
        #expect(found.rows[found.ids[found.ids.count - 1]] != nil)
        #expect(found.rows.count <= 2 * MailList.kept)
        let held = Set(found.rows.keys)
        await found.refresh()
        #expect(Set(found.rows.keys) == held)
        // A store answers for no more than 200 at once.
        #expect(try await list.mail.rows(found.ids, of: found.search).map(\.id) == found.ids)
    }

    @Test func anEmailThatLeftTheFolderIsNoLongerListedAndComesBackWithUndo() async throws {
        let list = try await samples()
        list.search.scope = .folder
        let found = try await find("is:unread", in: list.search)
        let ids = found.ids
        await found.show(ids[0])
        let opens = try #require(found.rows[ids[1]]?.opens)
        await list.archive(opens.thread, in: try #require(list.folder))
        #expect(found.ids == ids.filter { $0 != ids[1] })
        await list.undo(try #require(list.toast))
        #expect(found.ids == ids)
        #expect(found.rows[ids[1]]?.opens?.thread == opens.thread)
    }

    // MARK: The last searches

    @Test func aSearchIsKeptOnlyWhenItIsMeant() async throws {
        let list = try await samples()
        let search = list.search
        for text in ["l", "lis", "lisbon"] { _ = try await find(text, in: search) }
        #expect(try await list.mail.recentSearches().isEmpty)
        await search.submit()
        #expect(search.recent == ["lisbon"])
        // Pressed before the typing rested, it searches for all that is typed.
        search.text = "parcel"
        await search.submit()
        #expect(search.found?.text == "parcel")
        #expect(search.recent == ["parcel", "lisbon"])
        await search.run("lisbon")
        #expect(search.text == "lisbon" && search.found?.text == "lisbon")
        #expect(search.recent == ["lisbon", "parcel"])
        search.text = " "
        await search.submit()
        #expect(search.found == nil && search.recent.count == 2)
    }

    private func busy(for seconds: TimeInterval) { Thread.sleep(forTimeInterval: seconds) }

    @Test func searchPressedAsTheTypingRestsSearchesOnce() async throws {
        let search = try await samples().search
        search.text = "lisbon"
        try await Task.sleep(for: .milliseconds(50))
        // The rest ends while the main thread is busy, and Search comes before what waited for it.
        busy(for: 0.4)
        await search.submit()
        let found = try #require(search.found)
        try await Task.sleep(for: .milliseconds(500))
        #expect(search.found === found, "another took its place")
        try await until { !found.isSearching }
        #expect(!found.refusals.isEmpty)
    }

    @Test func searchPressedForWhatIsNoLongerTypedDoesNothing() async throws {
        let list = try await samples()
        let search = list.search
        let before = try await find("lis", in: search)
        let held = await hold(list.mail, for: 0.5)
        search.text = "lisbon"
        async let pressed: Void = search.submit()
        try await Task.sleep(for: .milliseconds(100))
        search.text = "lisbon m"
        await held.value
        await pressed
        #expect(before.asking.isEmpty && before.refusals.isEmpty, "the server was asked for the search before")
        #expect(try await list.mail.recentSearches().isEmpty)
    }

    @Test func theLastFiveAreOfferedAndOneOrAllAreRemoved() async throws {
        let list = try await samples()
        for text in ["one", "two", "three", "four", "five", "six"] { await list.search.run(text) }
        let search = MailList(mail: list.mail, account: list.account).search
        search.isOpen = true
        try await until { !search.recent.isEmpty }
        #expect(search.recent == ["six", "five", "four", "three", "two"])
        await search.forget("four")
        #expect(search.recent == ["six", "five", "three", "two"])
        #expect(try await list.mail.recentSearches() == search.recent)
        await search.forgetAll()
        #expect(search.recent.isEmpty)
        #expect(try await list.mail.recentSearches().isEmpty)
    }

    // MARK: Opening one

    @Test func ofTwoDraftsInOneConversationTheOneFoundOpens() async throws {
        let list = try await samples()
        let found = try await find("the inventory", in: list.search)
        await found.show(found.ids[0])
        let row = try #require(found.rows[found.ids[0]])
        let (opens, folder) = (try #require(row.opens), try #require(list.folders.first { $0.id == row.folder }))
        let older = try await list.mail.draft(opens.thread, in: folder, at: opens.message)
        #expect(try older.draft().fields.subject == "The list of furniture")
        let newest = try await list.mail.draft(opens.thread, in: folder, at: nil)
        #expect(try newest.draft().fields.subject == "Questions about the lease")
    }

    @Test func theLineOnTopIsFoundAgainAfterTheListMoved() async throws {
        let list = try await samples()
        #expect(list.top == nil)
        list.onScreen = Set(list.lines[0...3].map(\.id))
        #expect(list.top == nil, "there is nothing to scroll back to")
        list.onScreen = Set(list.lines[8...12].map(\.id))
        let top = list.lines[8].id
        let above = try #require(list.lines.lazy.compactMap { if case .thread(let id) = $0.id { id } else { nil } }.first)
        await list.archive(above, in: try #require(list.folder))
        #expect(list.lines[8].id != top && list.top == top)
    }

    @Test func aConversationOpensAtTheEmailFound() async throws {
        let list = try await samples()
        let found = try await find("eleven hours changes twice", in: list.search)
        await found.show(found.ids[0])
        let opens = try #require(found.rows[found.ids[0]]?.opens)
        let reader = Reader(thread: opens.thread, folder: try #require(list.folder), at: opens.message, mail: list.mail)
        await reader.load()
        #expect(reader.opened[opens.message] != nil)
        #expect(reader.newest != nil && reader.newest?.id != opens.message)
        #expect(reader.opened.count == 2)
    }
}

private extension Mail {
    func hold(for seconds: TimeInterval, begun: @Sendable () -> Void) {
        begun()
        Thread.sleep(forTimeInterval: seconds)
    }
}
