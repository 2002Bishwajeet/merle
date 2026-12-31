import Foundation
import Testing

@testable import Merle

/// A list with `count` made-up conversations, whose server can't be asked: no password came with them.
@MainActor func samples(_ count: UInt32 = 50) async throws -> MailList {
    let mail = try await Mail.withSamples(count)
    let list = MailList(mail: mail, account: try #require(try await mail.accounts().first))
    await list.refresh()
    return list
}

/// The samples as the app shows them.
@MainActor func samplesInASession() async throws -> (Session, MailList) {
    let session = Session { [mail = try await samples().mail] in mail }
    await session.load()
    return (session, try #require(session.shownList, "\(session.phase)"))
}

/// Signed in to mobile/fake-mail-server.py, which scripts/mobile-ios.sh runs, with the one email of its inbox here.
@MainActor func signedIn(as name: String = "search", store: String = UUID().uuidString) async throws -> MailList {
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

@MainActor func sync(_ list: MailList) async throws {
    var isInStep = false
    let syncing = Task { try await list.mail.sync(list.account.id) { if $0 == .inStep { isInStep = true } } }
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
    var shownList: MailList? { if case .signedIn(let list) = phase { list } else { nil } }
}

extension Mail {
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
