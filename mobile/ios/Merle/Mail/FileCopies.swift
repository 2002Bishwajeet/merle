import Foundation

/// Copies of attachments for the system to show or share, each in a folder of its own in the app's cache.
struct FileCopies: Sendable {
    var folder = URL.cachesDirectory.appending(path: "attachments", directoryHint: .isDirectory)

    /// Where a copy of the file called `name` goes, with nothing else beside it.
    func place(for name: String) throws -> URL {
        let own = folder.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(
            at: own,
            withIntermediateDirectories: true,
            // Unreadable while the phone is locked, but for one still being written.
            attributes: [.protectionKey: FileProtectionType.completeUnlessOpen]
        )
        return own.appending(path: name, directoryHint: .notDirectory)
    }

    func remove(_ copy: URL) { try? FileManager.default.removeItem(at: copy.deletingLastPathComponent()) }

    /// Removes what an app that was ended left behind.
    func removeAll() { try? FileManager.default.removeItem(at: folder) }
}
