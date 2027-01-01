import Foundation

/// The mail on this phone. Every call into the Rust side blocks: what reads the store runs on a queue of its own, one
/// call at a time, and what waits for a server runs beside it, so the list never waits for the network.
actor Mail {
    private let store: MailStore
    private let passwords: Passwords
    /// The sync of each account that has one.
    private var running: [UInt64: Syncing] = [:]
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
        try passwords.removeAll(but: store.accounts().map(\.id))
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
                if !known.contains(account) { _ = try store.removeAccount(account: account) }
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

    /// Signs in to an account's own servers with the password this phone keeps.
    nonisolated func testConnection(of account: UInt64) async throws {
        try await blocking { [store, passwords] in
            let password = try passwords.load(account) ?? ""
            try checkPassword(password: password)
            try store.signInAgain(account: account, password: password)
        }
    }

    /// Signs in to other servers for `account`, with the password it has when none is typed, then keeps both. Gives
    /// the notices to take away. Its sync is stopped meanwhile.
    nonisolated func changeServers(of account: AccountDetails, password typed: String, to form: ServerForm) async throws -> [UInt64] {
        try await blocking { [store, passwords] in
            let password = try typed.isEmpty ? passwords.load(account.id) ?? "" : typed
            let servers = try checkForm(email: account.email, password: password, form: form, found: account.servers)
            let gone = try store.changeServers(account: account.id, password: password, servers: servers)
            if !typed.isEmpty { try passwords.save(password, for: account.id) }
            return gone
        }
    }

    /// Takes `account` and its mail off this phone, and gives the notices to take away. Its sync is stopped first.
    nonisolated func remove(_ account: UInt64) async throws -> [UInt64] {
        try await blocking { [store] in try store.removeAccount(account: account) }
    }

    nonisolated func forgetPassword(of account: UInt64) async throws {
        try await blocking { [passwords] in try passwords.remove(account) }
    }

    /// Keeps `account` in step with its server until the task is cancelled, and tells `hear` how it goes, to the last.
    func sync(_ account: UInt64, hear: @escaping @MainActor (SyncNews) -> Void) async throws {
        let password = try passwords.load(account)
        let (news, feed) = AsyncStream.makeStream(of: SyncNews.self)
        let syncing = try await blocking { [store] in
            try store.startSync(account: account, password: password, watcher: Feed(news: feed))
        }
        running[account] = syncing
        // Not cancelled with the sync, which tells of the mail it still had while it stops.
        let hearing = Task { for await one in news { await hear(one) } }
        await withTaskCancellationHandler {
            await hearing.value
        } onCancel: {
            DispatchQueue.global(qos: .userInitiated).async {
                syncing.stop()
                feed.finish()
            }
        }
        running[account] = nil
    }

    /// Looks once for new mail of `account`, in less time than the system gives the app in the background.
    nonisolated func check(_ account: UInt64) async throws -> Checked {
        try await blocking { [store, passwords] in
            try store.checkMail(account: account, password: passwords.load(account), seconds: 20, zone: TimeZone.current.identifier)
        }
    }

    /// Checks every folder for new mail now.
    func checkNow() { running.values.forEach { $0.refresh() } }

    // MARK: Settings

    /// Reads or changes what the store keeps of them.
    func settings<Result: Sendable>(_ work: @Sendable (MailStore) throws -> Result) throws -> Result { try work(store) }

    // MARK: Lists

    func folders() throws -> [Folder] { try store.folders() }
    func tabs() throws -> [InboxTab] { try store.tabs() }

    /// The lines of a folder's list, or without one of every Inbox. The days are the phone's own.
    func lines(of folder: Folder?, tab: InboxTab?) throws -> [MailList.Line] {
        let listed = try folder.map { try store.conversations(folder: $0.id, tab: tab?.id) } ?? store.allInboxes(tab: tab?.id)
        return MailList.Line.lines(of: listed, in: .current)
    }

    /// The rows of `chosen`, without those that left their folder.
    func rows(_ chosen: [Chosen]) throws -> [Chosen: ThreadSummary] {
        var rows: [Chosen: ThreadSummary] = [:]
        // A folder at a time: a row doesn't say its own, and one conversation can be in two Inboxes.
        for (folder, chosen) in Dictionary(grouping: chosen, by: \.folder) {
            for row in try store.rows(chosen: chosen) { rows[Chosen(folder: folder, thread: row.id)] = row }
        }
        return rows
    }

    /// What is snoozed, the soonest due first.
    func snoozed() throws -> [SnoozedThread] { try store.snoozed() }

    // MARK: The Inbox's tabs. A change has the syncs file the Inboxes again.

    func tabSettings() throws -> [TabSettings] { try store.tabSettings() }

    /// Makes a tab called `name` and gives its id.
    func addTab(_ name: String) throws -> String {
        defer { wake() }
        return try store.addTab(name: name)
    }

    func renameTab(_ tab: String, to name: String) throws {
        defer { wake() }
        try store.renameTab(tab: tab, name: name)
    }

    func hideTab(_ tab: String, _ hidden: Bool) throws {
        defer { wake() }
        try store.hideTab(tab: tab, hidden: hidden)
    }

    func moveTab(_ tab: String, to place: Int) throws {
        defer { wake() }
        try store.moveTab(tab: tab, place: UInt32(clamping: place))
    }

    func learn(_ learns: Bool, in tab: String) throws {
        defer { wake() }
        try store.setTabLearns(tab: tab, learns: learns)
    }

    func setRules(_ rules: [MailRule], of tab: String) throws {
        defer { wake() }
        try store.setTabRules(tab: tab, rules: rules)
    }

    func deleteTab(_ tab: String) throws -> Undoable {
        defer { wake() }
        return try store.deleteTab(tab: tab)
    }

    /// How many conversations of the Inboxes `tab` would list with `rules`.
    func count(in tab: String, with rules: [MailRule]) throws -> UInt64 { try store.tabWouldHold(tab: tab, rules: rules) }

    /// The tab a conversation of an Inbox is under.
    func tab(of chosen: Chosen) throws -> String { try store.tabOf(folder: chosen.folder, thread: chosen.thread) }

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

    // MARK: Changes, which the running syncs take to the servers at once

    func mark(_ message: MessageSummary, read: Bool) throws {
        defer { wake() }
        try store.markRead(folder: message.folder, message: message.id, read: read)
    }

    func star(_ thread: UInt64, in folder: Folder, _ starred: Bool) throws {
        defer { wake() }
        try store.setStarred(folder: folder.id, thread: thread, starred: starred)
    }

    /// Does `action` with all of `chosen` at once, and says with which it could.
    func act(_ action: ListAction, on chosen: [Chosen]) throws -> (change: Undoable, changed: [Chosen]) {
        defer { wake() }
        let change = try store.actOn(chosen: chosen, action: action)
        return (change, change.changed())
    }

    /// Brings what is snoozed back to its folder's list now.
    func unsnooze(_ chosen: Chosen) throws -> Undoable {
        defer { wake() }
        return try store.unsnooze(folder: chosen.folder, thread: chosen.thread)
    }

    /// Brings back what was snoozed until now, and says when the next is due.
    func wakeSnoozed() throws -> Date? {
        defer { wake() }
        return try store.wakeSnoozed()
    }

    func undo(_ change: Undoable) throws {
        defer { wake() }
        try store.undo(change: change)
    }

    /// Hands an answer to the invitation in `message` over to be sent, and gives its draft.
    func respond(to message: UInt64, _ answer: InvitationAnswer) throws -> UInt64 {
        defer { wake() }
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
        defer { wake() }
        try store.sendAt(draft: draft, at: time)
    }

    func deleteScheduled(_ draft: UInt64) throws {
        defer { wake() }
        try store.deleteScheduled(draft: draft)
    }

    /// Whether a message is on its way, or due while the server `isReachable`.
    func isSending(isReachable: Bool) throws -> Bool { try store.isSending(online: isReachable) }

    /// Ends the time to undo of what was sent.
    func sendUndoableNow() throws {
        defer { wake() }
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

    func wake() { running.values.forEach { $0.wake() } }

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
