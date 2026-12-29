import Foundation
import Observation

/// The Inbox as the list shows it: the id of every conversation, and the rows near the ones on screen.
@MainActor @Observable
final class Inbox {
    enum Phase: Equatable {
        case opening
        case ready
        case failed(String)
    }

    static let pageSize = 50
    private static let keptPages = 6

    private(set) var phase = Phase.opening
    private(set) var ids: [UInt64] = []
    private(set) var unread: UInt64 = 0
    private var pages: [Int: [UInt64: ThreadSummary]] = [:]
    private var loading: Set<Int> = []
    private var mail: Mail?
    private var folder: Folder?

    private let open: @Sendable () throws -> Mail

    init(open: @escaping @Sendable () throws -> Mail = { try Mail.onThisPhone() }) {
        self.open = open
    }

    func load() async {
        guard mail == nil else { return }
        do {
            let open = open
            let mail = try await Task.detached { try open() }.value
            self.mail = mail
            if let folder = try await mail.inbox() {
                self.folder = folder
                unread = folder.unread
                ids = try await mail.threadIDs(in: folder)
            }
            phase = .ready
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    func row(at index: Int) -> ThreadSummary? {
        pages[index / Self.pageSize]?[ids[index]]
    }

    /// Loads the page of the row at `index`, and lets go of the pages furthest from it.
    func show(_ index: Int) async {
        let page = index / Self.pageSize
        guard let mail, let folder, pages[page] == nil, loading.insert(page).inserted else { return }
        defer { loading.remove(page) }
        let first = page * Self.pageSize
        let wanted = Array(ids[first..<min(first + Self.pageSize, ids.count)])
        do {
            let rows = try await mail.threads(wanted, in: folder)
            pages[page] = Dictionary(rows.map { ($0.id, $0) }) { first, _ in first }
            while pages.count > Self.keptPages, let far = pages.keys.max(by: { abs($0 - page) < abs($1 - page) }) {
                pages[far] = nil
            }
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }
}
