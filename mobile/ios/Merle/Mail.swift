import Foundation

/// The mail store, off the main thread: every call into the Rust side blocks.
actor Mail {
    private let store: MailStore

    init(directory: URL, key: Data) throws {
        try FileManager.default.createDirectory(
            at: directory,
            withIntermediateDirectories: true,
            // Mail stays readable after the first unlock, so it can arrive while the phone is locked.
            attributes: [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication]
        )
        store = try MailStore.open(path: directory.appending(path: "mail.db").path(percentEncoded: false), key: key)
        #if DEBUG
        try store.addSampleMail(count: 10_000)
        #endif
    }

    static func onThisPhone() throws -> Mail {
        let support = URL.applicationSupportDirectory.appending(path: "Merle", directoryHint: .isDirectory)
        return try Mail(directory: support, key: StoreKey.load())
    }

    func accounts() throws -> [MailAccount] { try store.accounts() }
    func folders() throws -> [Folder] { try store.folders() }
    func tabs() throws -> [InboxTab] { try store.tabs() }

    /// The lines of a folder's list. The days are the phone's own.
    func lines(of folder: Folder, tab: InboxTab?) throws -> [MailList.Line] {
        MailList.Line.lines(of: try store.conversations(folder: folder.id, tab: tab?.id), in: .current)
    }

    func threads(_ ids: [UInt64], in folder: Folder) throws -> [ThreadSummary] {
        try store.threads(folder: folder.id, ids: ids)
    }

    func conversation(_ thread: UInt64, in folder: Folder) throws -> Conversation {
        try store.conversation(folder: folder.id, thread: thread)
    }

    func open(_ message: UInt64, loadingImages: Bool = false) throws -> OpenedMessage {
        try store.openMessage(id: message, loadImages: loadingImages)
    }

    func alwaysLoadImages(from email: String) throws { try store.alwaysLoadImages(email: email, load: true) }

    func decide(_ decision: KeyDecision, on key: SenderKey) throws {
        try store.decideKey(email: key.email, fingerprint: key.fingerprint, decision: decision)
    }

    func mark(_ message: MessageSummary, read: Bool) throws {
        try store.markRead(folder: message.folder, message: message.id, read: read)
    }

    func star(_ thread: UInt64, in folder: Folder, _ starred: Bool) throws {
        try store.setStarred(folder: folder.id, thread: thread, starred: starred)
    }

    func archive(_ thread: UInt64, in folder: Folder) throws -> Undoable {
        try store.archive(folder: folder.id, thread: thread)
    }

    func trash(_ thread: UInt64, in folder: Folder) throws -> Undoable {
        try store.trash(folder: folder.id, thread: thread)
    }

    func undo(_ change: Undoable) throws { try store.undo(change: change) }
}

extension Error {
    /// What went wrong, as a sentence to show.
    var words: String {
        switch self as? MailError {
        case .WrongKey(let words), .KeyLength(let words), .Store(let words), .Gone(let words), .KeyChanged(let words),
            .SignInRefused(let words), .Unreachable(let words), .Untrusted(let words), .Server(let words), .TooLarge(let words):
            words
        case nil: localizedDescription
        }
    }
}
