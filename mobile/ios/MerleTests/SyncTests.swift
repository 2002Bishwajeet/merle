import Foundation
import Network
import Testing
@testable import Merle

/// Against the test mail server on this Mac (scripts/fixture/up.sh and seed.sh); skipped while it isn't running.
struct SyncTests {
    private static let port: UInt16 = 31993

    private static func serverIsUp() async -> Bool {
        let connection = NWConnection(host: "127.0.0.1", port: .init(rawValue: port)!, using: .tcp)
        defer { connection.cancel() }
        return await withCheckedContinuation { answer in
            connection.stateUpdateHandler = { state in
                switch state {
                case .ready: answer.resume(returning: true)
                case .waiting, .failed: answer.resume(returning: false)
                default: return
                }
                connection.stateUpdateHandler = nil
            }
            connection.start(queue: .global())
        }
    }

    @Test(.enabled("the test mail server isn't running") { await serverIsUp() })
    func theInboxOfAServerSyncsAndItsMailOpens() throws {
        let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = try MailStore.open(path: directory.appending(path: "mail.db").path, key: Data(repeating: 1, count: 32))
        let (alice, password) = ("alice@rust-mail.test", "alice-fixture-pw")
        let servers = Servers(
            imapHost: "127.0.0.1", imapPort: Self.port, imapStarttls: false, username: alice,
            smtpHost: "127.0.0.1", smtpPort: 31465, smtpStarttls: false, smtpUsername: alice
        )
        let account = try store.addAccount(email: alice, password: password, servers: servers)
        try store.sync(account: account, password: password)

        let inbox = try #require(try store.folders().first { $0.role == .inbox })
        let rows = try store.threads(folder: inbox.id, ids: try store.conversations(folder: inbox.id, tab: nil).map(\.id))
        #expect(rows.count > 20)
        let pages = try rows.prefix(20).filter { row in
            let message = try #require(try store.conversation(folder: inbox.id, thread: row.id).messages.last)
            try store.download(message: message.id, password: password)
            let body = try store.openMessage(id: message.id, loadImages: false).body
            #expect(body != .notDownloaded)
            if case .html = body { return true }
            return false
        }
        #expect(!pages.isEmpty)
    }
}
