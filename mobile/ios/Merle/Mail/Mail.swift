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

    /// Signs in to an account's own servers again, with a new password that is then kept.
    nonisolated func signIn(again account: UInt64, password: String) async throws {
        try await blocking { [store, passwords] in
            try store.signInAgain(account: account, password: password)
            try passwords.save(password, for: account)
        }
    }

    /// Keeps `account` in step with its server until the task is cancelled, and tells `hear` how it goes.
    func sync(_ account: UInt64, hear: @MainActor (SyncNews) -> Void) async throws {
        let password = try passwords.load(account)
        let (news, feed) = AsyncStream.makeStream(of: SyncNews.self)
        let syncing = try await blocking { [store] in
            try store.startSync(account: account, password: password, watcher: Feed(news: feed))
        }
        running = syncing
        for await one in news { await hear(one) }
        running = nil
        try await blocking { syncing.stop() }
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

    /// Gets the text of an email that isn't here yet.
    nonisolated func download(_ message: UInt64, of account: UInt64) async throws {
        try await blocking { [store, passwords] in
            try store.download(message: message, password: try passwords.load(account))
        }
    }

    /// Writes the file at `place` to `copy`, from the server when it isn't here; false when `progress` was stopped.
    nonisolated func save(_ place: Files.Place, for account: UInt64, to copy: URL, progress: FileDownload) async throws -> Bool {
        try await blocking { [store, passwords] in
            try store.saveAttachment(
                message: place.message, file: place.file, path: copy.path(percentEncoded: false),
                password: passwords.load(account), progress: progress
            )
        }
    }

    func alwaysLoadImages(from email: String) throws { try store.alwaysLoadImages(email: email, load: true) }

    func decide(_ decision: KeyDecision, on key: SenderKey) throws {
        try store.decideKey(email: key.email, fingerprint: key.fingerprint, decision: decision)
    }

    // MARK: Searching

    /// Searches the phone, in `folder` or else in every folder; nil when `text` has nothing to search for.
    func search(_ text: String, in folder: UInt64?) throws -> (search: MailSearch, results: SearchResults)? {
        try store.search(text: text, folder: folder).map { ($0, $0.results()) }
    }

    func rows(_ ids: [UInt64], of search: MailSearch) throws -> [FoundEmail] {
        // The most a store answers at once.
        let page = 2 * MailList.kept
        return try stride(from: 0, to: ids.count, by: page).flatMap { try search.rows(ids: Array(ids[$0...].prefix(page))) }
    }

    /// Asks the server of `account` for more, which can take minutes.
    nonisolated func askServer(_ account: UInt64, for search: MailSearch) async throws -> SearchResults {
        try await blocking { [passwords] in try search.askServer(account: account, password: passwords.load(account)) }
    }

    func recentSearches() throws -> [String] { try store.recentSearches() }

    // Each of these answers with the searches kept after it.

    func remember(_ search: MailSearch) throws -> [String] {
        try search.remember()
        return try store.recentSearches()
    }

    func forgetSearch(_ text: String) throws -> [String] {
        try store.forgetSearch(text: text)
        return try store.recentSearches()
    }

    func forgetSearches() throws -> [String] {
        try store.forgetSearches()
        return try store.recentSearches()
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

    func snooze(_ thread: UInt64, in folder: Folder, until: Date) throws -> Undoable {
        defer { running?.wake() }
        return try store.snooze(folder: folder.id, thread: thread, until: until)
    }

    /// Brings back what was snoozed until now, and says when the next is due.
    func wakeSnoozed() throws -> Date? {
        defer { running?.wake() }
        return try store.wakeSnoozed()
    }

    func move(_ thread: UInt64, in folder: Folder, to other: Folder) throws -> Undoable {
        defer { running?.wake() }
        return try store.moveTo(folder: folder.id, thread: thread, to: other.id)
    }

    func junk(_ thread: UInt64, in folder: Folder) throws -> Undoable {
        defer { running?.wake() }
        return try store.junk(folder: folder.id, thread: thread)
    }

    func notJunk(_ thread: UInt64, in folder: Folder) throws -> Undoable {
        defer { running?.wake() }
        return try store.notJunk(folder: folder.id, thread: thread)
    }

    func undo(_ change: Undoable) throws {
        defer { running?.wake() }
        try store.undo(change: change)
    }

    /// Hands an answer to the invitation in `message` over to be sent, and gives its draft.
    func respond(to message: UInt64, _ answer: InvitationAnswer) throws -> UInt64 {
        defer { running?.wake() }
        return try store.answerInvitation(message: message, answer: answer)
    }

    /// Leaves the list `message` came from, which can wait for its server, and gives what to say.
    nonisolated func unsubscribe(from message: UInt64) async throws -> String {
        let told = try await blocking { [store] in try store.unsubscribe(message: message) }
        await wake()
        return told
    }

    // MARK: What was handed over to be sent

    func scheduled() throws -> [ScheduledGroup] { try store.scheduled() }

    /// Sends the message `draft` at another time, or now without one.
    func send(_ draft: UInt64, at time: Date?) throws {
        defer { running?.wake() }
        try store.sendAt(draft: draft, at: time)
    }

    func deleteScheduled(_ draft: UInt64) throws {
        defer { running?.wake() }
        try store.deleteScheduled(draft: draft)
    }

    /// Whether a message is on its way, or due while the server `isReachable`.
    func isSending(isReachable: Bool) throws -> Bool { try store.isSending(online: isReachable) }

    /// Ends the time to undo of what was sent.
    func sendUndoableNow() throws {
        defer { running?.wake() }
        _ = try store.sendUndoableNow()
    }

    // MARK: Writing

    func write(from account: UInt64) throws -> Writing { try store.write(account: account) }

    /// The answer to `message`. A forward gets the files that are still on the server.
    nonisolated func answer(_ message: UInt64, _ kind: AnswerKind, of account: UInt64) async throws -> Writing {
        try await blocking { [store, passwords] in
            try store.answer(message: message, kind: kind, password: kind == .forward ? try? passwords.load(account) : nil)
        }
    }

    func draft(_ id: UInt64) throws -> Writing { try store.openDraft(id: id) }
    /// The one at `message` in a conversation of Drafts, or its newest.
    func draft(_ thread: UInt64, in folder: Folder, at message: UInt64?) throws -> Writing {
        try store.editDraft(folder: folder.id, thread: thread, message: message)
    }

    /// The drafts of `account` that only this phone has.
    func draftsHere(_ account: UInt64) throws -> [ThreadSummary] { try store.draftsHere(account: account) }

    /// Asks online for a key of `email`, which can take half a minute; what to say when nothing new came of it.
    nonisolated func findKey(_ email: String) async throws -> String? {
        try await blocking { [store] in try store.findKey(email: email) }
    }

    /// Does `work` to a message being written. After one that ends the writing, `wake` has the sync send or save it.
    func with<Result: Sendable>(_ writing: Writing, _ work: @Sendable (Writing) throws -> Result) throws -> Result {
        try work(writing)
    }

    /// Attaches a copy of `file` beside the queue: what is typed goes on being kept while a large one is copied.
    nonisolated func attach(_ file: URL, to writing: Writing) async throws {
        try await blocking { _ = try writing.attach(name: file.lastPathComponent, path: file.path(percentEncoded: false)) }
    }

    func wake() { running?.wake() }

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
