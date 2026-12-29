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

    func inbox() throws -> Folder? {
        try store.folders().first { $0.role == .inbox }
    }

    func threadIDs(in folder: Folder) throws -> [UInt64] {
        try store.threadIds(folder: folder.id)
    }

    func threads(_ ids: [UInt64], in folder: Folder) throws -> [ThreadSummary] {
        try store.threads(folder: folder.id, ids: ids)
    }
}
