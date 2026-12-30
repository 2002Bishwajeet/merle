import Foundation
import Observation

/// Gets the files of the emails being read, one at a time, for the system to show or to share. Its copy of a file
/// is gone once the system closes it.
@MainActor @Observable
final class Files {
    enum Purpose { case open, share }

    struct Place: Hashable {
        let message: UInt64
        let file: UInt64
    }

    struct Copy: Identifiable, Equatable {
        let url: URL
        var id: URL { url }
    }

    /// The one on its way.
    private(set) var getting: Place?
    /// How many bytes of it came.
    private(set) var written: UInt64 = 0
    private(set) var failure: (place: Place, words: String)?
    var opened: URL? { didSet { if let oldValue, oldValue != opened { copies.remove(oldValue) } } }
    var shared: Copy? { didSet { if let oldValue, oldValue != shared { copies.remove(oldValue.url) } } }
    private var download: FileDownload?
    private let mail: Mail
    private let account: UInt64
    private let copies: FileCopies

    init(mail: Mail, account: UInt64, copies: FileCopies = FileCopies()) {
        self.mail = mail
        self.account = account
        self.copies = copies
    }

    /// Gets the file at `place`, called `name`, unless it is stopped meanwhile or another is asked for. One already on
    /// its way goes on as it was asked for.
    func get(_ place: Place, named name: String, to purpose: Purpose) async {
        guard getting != place else { return }
        stop()
        failure = nil
        let download = FileDownload()
        self.download = download
        (getting, written) = (place, 0)
        let watching = Task {
            while !Task.isCancelled, self.download === download {
                written = download.written()
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
        defer {
            watching.cancel()
            if self.download === download { stop() }
        }
        do {
            let copy = try copies.place(for: name)
            var isWanted = false
            defer { if !isWanted { copies.remove(copy) } }
            let isWhole = try await mail.save(place, for: account, to: copy, progress: download)
            isWanted = isWhole && self.download === download
            guard isWanted else { return }
            switch purpose {
            case .open: opened = copy
            case .share: shared = Copy(url: copy)
            }
        } catch {
            if self.download === download { failure = (place, error.words) }
        }
    }

    /// Stops the one on its way. What came of it is removed once the server's answer is out of the way.
    func stop() {
        download?.stop()
        download = nil
        getting = nil
    }
}
