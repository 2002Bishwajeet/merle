import Foundation

/// The mail on this phone. Every call into the Rust side blocks: what reads the store runs on a queue of its own, one
/// call at a time, and what waits for a server runs beside it, so the list never waits for the network.
actor Mail {
    private let store: MailStore
    private let passwords: Passwords
    private var running: Syncing?
    private let queue = DispatchSerialQueue(label: "email.merle.mail", qos: .userInitiated)

    nonisolated var unownedExecutor: UnownedSerialExecutor { queue.asUnownedSerialExecutor() }

    init(directory: URL, key: Data, passwords: Passwords) throws {
        try FileManager.default.createDirectory(
            at: directory,
            withIntermediateDirectories: true,
            // Mail stays readable after the first unlock, so it can arrive while the phone is locked.
            attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication]
        )
        // Its key stays on this phone, so a copy in a backup couldn't be opened on another.
        var kept = directory
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try kept.setResourceValues(values)
        store = try MailStore.open(path: directory.appending(path: "mail.db").path(percentEncoded: false), key: key)
        self.passwords = passwords
        if try store.accounts().isEmpty { try passwords.removeAll() }
    }

    // MARK: Accounts

    func accounts() throws -> [MailAccount] { try store.accounts() }

    /// Signs in to both servers, then keeps the account and its password.
    nonisolated func signIn(email: String, password: String, servers: Servers) async throws -> UInt64 {
        try await blocking { [store, passwords] in
            let known = try store.accounts().map(\.id)
            let account = try store.addAccount(email: email, password: password, servers: servers)
            do {
                try passwords.save(password, for: account)
            } catch {
                if !known.contains(account) { try store.removeAccount(account: account) }
                throw error
            }
            return account
        }
    }

    /// Signs in to an account's own servers again, with a new password.
    nonisolated func signIn(again account: MailAccount, password: String) async throws {
        let servers = try await servers(of: account.id)
        _ = try await signIn(email: account.person.email, password: password, servers: servers)
    }

    private func servers(of account: UInt64) throws -> Servers { try store.servers(account: account) }

    /// Keeps `account` in step with its server until the task is cancelled, and tells `hear` how it goes. False at
    /// once without a password to sign in with.
    func sync(_ account: UInt64, hear: @MainActor (SyncNews) -> Void) async throws -> Bool {
        guard let password = try passwords.load(account) else { return false }
        let (news, feed) = AsyncStream.makeStream(of: SyncNews.self)
        let syncing = try await blocking { [store] in
            try store.startSync(account: account, password: password, watcher: Feed(news: feed))
        }
        running = syncing
        for await one in news { await hear(one) }
        running = nil
        try await blocking { syncing.stop() }
        return true
    }

    /// Checks every folder for new mail now.
    func checkNow() { running?.refresh() }

    // MARK: Lists

    func folders() throws -> [Folder] { try store.folders() }
    func tabs() throws -> [InboxTab] { try store.tabs() }

    /// The lines of a folder's list. The days are the phone's own.
    func lines(of folder: Folder, tab: InboxTab?) throws -> [MailList.Line] {
        MailList.Line.lines(of: try store.conversations(folder: folder.id, tab: tab?.id), in: .current)
    }

    func threads(_ ids: [UInt64], in folder: Folder) throws -> [ThreadSummary] {
        try store.threads(folder: folder.id, ids: ids)
    }

    // MARK: Reading

    func conversation(_ thread: UInt64, in folder: Folder) throws -> Conversation {
        try store.conversation(folder: folder.id, thread: thread)
    }

    func open(_ message: UInt64, loadingImages: Bool = false) throws -> OpenedMessage {
        try store.openMessage(id: message, loadImages: loadingImages)
    }

    /// Gets the text of an email that isn't here yet; false without a password to sign in with.
    nonisolated func download(_ message: UInt64, of account: UInt64) async throws -> Bool {
        try await blocking { [store, passwords] in
            guard let password = try passwords.load(account) else { return false }
            try store.download(message: message, password: password)
            return true
        }
    }

    func alwaysLoadImages(from email: String) throws { try store.alwaysLoadImages(email: email, load: true) }

    func decide(_ decision: KeyDecision, on key: SenderKey) throws {
        try store.decideKey(email: key.email, fingerprint: key.fingerprint, decision: decision)
    }

    // MARK: Changes, which a running sync takes to the server at once

    func mark(_ message: MessageSummary, read: Bool) throws {
        defer { running?.wake() }
        try store.markRead(folder: message.folder, message: message.id, read: read)
    }

    func star(_ thread: UInt64, in folder: Folder, _ starred: Bool) throws {
        defer { running?.wake() }
        try store.setStarred(folder: folder.id, thread: thread, starred: starred)
    }

    func archive(_ thread: UInt64, in folder: Folder) throws -> Undoable {
        defer { running?.wake() }
        return try store.archive(folder: folder.id, thread: thread)
    }

    func trash(_ thread: UInt64, in folder: Folder) throws -> Undoable {
        defer { running?.wake() }
        return try store.trash(folder: folder.id, thread: thread)
    }

    func undo(_ change: Undoable) throws {
        defer { running?.wake() }
        try store.undo(change: change)
    }

    #if DEBUG
    func addSamples(_ count: UInt32) throws { try store.addSampleMail(count: count) }
    #endif
}

/// Hands a sync's news on in order, from the sync's own thread.
private final class Feed: SyncWatcher {
    private let news: AsyncStream<SyncNews>.Continuation

    init(news: AsyncStream<SyncNews>.Continuation) { self.news = news }

    func heard(news: SyncNews) { self.news.yield(news) }
}
