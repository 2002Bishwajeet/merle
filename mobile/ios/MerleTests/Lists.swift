import Foundation
import Testing

@testable import Merle

/// A list with `count` made-up conversations, whose server can't be asked: no password came with them.
@MainActor func samples(_ count: UInt32 = 50) async throws -> MailList {
    let mail = try await Mail.withSamples(count)
    let list = MailList(mail: mail, accounts: try await mail.accounts())
    await list.refresh()
    return list
}

/// The samples as the app shows them.
@MainActor func samplesInASession() async throws -> (Session, MailList) {
    let session = Session(kept: .ofNobody()) { [mail = try await samples().mail] in mail }
    await session.load()
    return (session, try #require(session.shownList, "\(session.phase)"))
}

/// Signed in to mobile/fake-mail-server.py, which scripts/mobile-ios.sh runs, with the one email of its inbox here.
@MainActor func signedIn(as name: String = "search", store: String = UUID().uuidString) async throws -> MailList {
    let mail = try Mail.forTests(name: store)
    _ = try await mail.signIn(toFake: name)
    let list = MailList(mail: mail, accounts: try await mail.accounts())
    try await sync(list)
    #expect(list.lines.count > 0)
    return list
}

/// The samples beside an account of the fake server, both shown.
@MainActor func twoAccounts() async throws -> MailList {
    let mail = try await Mail.withSamples()
    let other = try await mail.signIn(toFake: "second")
    let list = MailList(mail: mail, accounts: try await mail.accounts())
    try await sync(list, other)
    #expect(list.accounts.count == 2 && list.folder == nil)
    return list
}

@MainActor func sync(_ list: MailList, _ account: UInt64? = nil) async throws {
    var isInStep = false
    let syncing = Task { try await list.mail.sync(account ?? list.account.id) { if $0 == .inStep { isInStep = true } } }
    try await until { isInStep }
    syncing.cancel()
    try await syncing.value
    await list.refresh()
}

@MainActor func until(_ holds: () -> Bool) async throws {
    for _ in 0..<500 where !holds() { try await Task.sleep(for: .milliseconds(20)) }
    try #require(holds())
}

/// The conversation called `subject` in the folder shown, opened, with the tab it is in.
@MainActor func open(_ subject: String, in list: MailList) async throws -> Reader {
    var row: ThreadSummary?
    for tab in list.tabs where row == nil {
        await list.choose(tab)
        await list.show(0)
        row = list.rows.values.first { $0.subject == subject }
    }
    let thread = try #require(row, "\(subject) isn't there").id
    let reader = Reader(thread: thread, folder: try #require(list.folder), mail: list.mail)
    await reader.load()
    #expect(reader.failure == nil && reader.newest != nil)
    return reader
}

extension Session {
    /// The sync of the first account, which most tests have alone.
    var link: Link { link(of: list?.accounts.first?.id ?? 0) }
    func hear(_ news: SyncNews) { hear(news, of: list?.accounts.first?.id ?? 0) }

    var shownList: MailList? { if case .signedIn(let list) = phase { list } else { nil } }
}

/// Keeps the store busy from when this returns until it is let go.
@MainActor func hold(_ mail: Mail) async -> Hold {
    let (begun, beginning) = AsyncStream.makeStream(of: Void.self)
    let end = DispatchSemaphore(value: 0)
    let held = Task { await mail.hold(until: end) { beginning.finish() } }
    for await _ in begun {}
    return Hold(end: end, held: held)
}

struct Hold {
    fileprivate let end: DispatchSemaphore
    fileprivate let held: Task<Void, Never>

    func letGo() async {
        end.signal()
        await held.value
    }
}

extension Mail {
    /// A test that fails before it lets go doesn't hold up the others for good.
    fileprivate func hold(until end: DispatchSemaphore, begun: @Sendable () -> Void) {
        begun()
        _ = end.wait(timeout: .now() + 30)
    }

    /// Signs in to mobile/fake-mail-server.py with an address that begins with `name`.
    nonisolated func signIn(toFake name: String) async throws -> UInt64 {
        let address = "\(name)-\(UUID().uuidString)@merle.invalid"
        let servers = Servers(
            imapHost: "127.0.0.1", imapPort: 31994, username: address,
            smtpHost: "127.0.0.1", smtpPort: 31466, smtpStarttls: true, smtpUsername: address
        )
        return try await signIn(email: address, password: "right-password", servers: servers)
    }

    static func withSamples(_ count: UInt32 = 50) async throws -> Mail {
        let mail = try Mail.forTests()
        try await mail.addSamples(count)
        return mail
    }

    @MainActor func newMessage() async throws -> Composer {
        let account = try #require(try await accounts().first)
        return try await Composer(write(from: account.id), mail: self)
    }
}

extension UserDefaults {
    /// Preferences of their own, empty.
    static func ofNobody() -> UserDefaults { UserDefaults(suiteName: UUID().uuidString)! }
}

extension MailList {
    /// The conversation `thread` as the folder shown lists it.
    func chosen(_ thread: UInt64) -> Chosen { Chosen(folder: folder?.id ?? 0, thread: thread) }

    func can(_ action: RowAction, _ chosen: [Chosen]) -> Bool { can(action, in: folders(of: chosen)) }
    func movable(_ chosen: [Chosen]) -> Destinations { movable(from: folders(of: chosen)) }

    func lists(_ chosen: Chosen) -> Bool { lines.contains { $0.id == .thread(chosen) } }
}
