import Foundation
import Observation

/// What the app just did, and the change to take back where there is one.
struct Toast {
    let id = UUID()
    let text: String
    var change: Undoable?
}

/// A mailbox as the list shows it: its lines from top to bottom, and the rows near the ones on screen.
@MainActor @Observable
final class MailList {
    enum Phase: Equatable {
        case opening
        case ready
        case failed(String)
    }

    struct Line: Identifiable, Equatable, Sendable {
        enum ID: Hashable, Sendable {
            case day(Date)
            case thread(UInt64)
        }

        let id: ID
        let position: Int
    }

    /// How many rows are asked for at once, and how far from the row on screen they are kept.
    nonisolated static let page = 50
    nonisolated static let kept = 150

    private(set) var phase = Phase.opening
    private(set) var account: MailAccount?
    private(set) var folders: [Folder] = []
    private(set) var tabs: [InboxTab] = []
    private(set) var folder: Folder?
    private(set) var tab: InboxTab?
    private(set) var lines: [Line] = []
    private(set) var rows: [UInt64: ThreadSummary] = [:]
    var toast: Toast?

    private(set) var mail: Mail?
    private var loading: Set<UInt64> = []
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
            account = try await mail.accounts().first
            tabs = try await mail.tabs()
            tab = tabs.first
            folders = try await mail.folders()
            folder = folders.first { $0.role == .inbox } ?? folders.first
            await refresh()
            if phase == .opening { phase = .ready }
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    func choose(_ folder: Folder) async {
        self.folder = folder
        await startOver()
    }

    func choose(_ tab: InboxTab) async {
        self.tab = tab
        await startOver()
    }

    private func startOver() async {
        lines = []
        rows = [:]
        await refresh()
    }

    /// Loads the rows around the one at `position`, and lets go of those far from it.
    func show(_ position: Int) async {
        guard let mail, let folder else { return }
        let first = position / Self.page * Self.page
        let wanted = threads(first..<first + Self.page).filter { rows[$0] == nil && !loading.contains($0) }
        guard !wanted.isEmpty else { return }
        loading.formUnion(wanted)
        defer { loading.subtract(wanted) }
        do {
            let found = try await mail.threads(wanted, in: folder)
            guard folder.id == self.folder?.id else { return }
            for row in found { rows[row.id] = row }
            if rows.count > 2 * Self.kept {
                let near = Set(threads(position - Self.kept..<position + Self.kept))
                rows = rows.filter { near.contains($0.key) }
            }
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    private func threads(_ positions: Range<Int>) -> [UInt64] {
        lines[positions.clamped(to: lines.indices)].compactMap { line in
            if case .thread(let id) = line.id { id } else { nil }
        }
    }

    /// Reads the folders and the list again, and the row of `thread`, which something changed.
    func refresh(_ thread: UInt64? = nil) async {
        guard let mail, let folder else { return }
        let tab = folder.role == .inbox ? tab : nil
        do {
            let folders = try await mail.folders()
            let lines = try await mail.lines(of: folder, tab: tab)
            let changed = if let thread { try await mail.threads([thread], in: folder) } else { [ThreadSummary]() }
            guard folder.id == self.folder?.id, tab == nil || tab == self.tab else { return }
            self.folders = folders
            self.folder = folders.first { $0.id == folder.id }
            self.lines = lines
            if let thread { rows[thread] = changed.first }
        } catch {
            phase = .failed(error.localizedDescription)
        }
    }

    func archive(_ thread: UInt64) async {
        await move(thread, String(localized: "Archived")) { try await $0.archive(thread, in: $1) }
    }

    func trash(_ thread: UInt64) async {
        await move(thread, String(localized: "Moved to Trash")) { try await $0.trash(thread, in: $1) }
    }

    private func move(_ thread: UInt64, _ done: String, _ move: (Mail, Folder) async throws -> Undoable) async {
        guard let mail, let folder else { return }
        do {
            toast = Toast(text: done, change: try await move(mail, folder))
        } catch {
            toast = Toast(text: error.localizedDescription)
        }
        await refresh(thread)
    }

    func undo(_ toast: Toast) async {
        guard let mail, let change = toast.change else { return }
        self.toast = nil
        do {
            try await mail.undo(change)
        } catch {
            self.toast = Toast(text: error.localizedDescription)
        }
        await refresh()
    }

    /// For what the mockups show and nobody has built yet.
    func notBuilt(_ name: String) {
        toast = Toast(text: "\(name) isn't built yet")
    }
}

extension MailList.Line {
    /// `listed`, newest first, with a heading above the first conversation of each day.
    static func lines(of listed: [Listed], in calendar: Calendar) -> [Self] {
        var lines: [Self] = []
        lines.reserveCapacity(listed.count + listed.count / 8)
        var day: DateInterval?
        for conversation in listed {
            if let date = conversation.date, day.map({ date < $0.start || date >= $0.end }) ?? true,
                let its = calendar.dateInterval(of: .day, for: date)
            {
                day = its
                lines.append(Self(id: .day(its.start), position: lines.count))
            }
            lines.append(Self(id: .thread(conversation.id), position: lines.count))
        }
        return lines
    }
}

extension Folder {
    var canArchive: Bool { ![.archive, .trash, .junk, .drafts].contains(role) }
    var canTrash: Bool { role != .trash }

    var title: String {
        switch role {
        case .inbox: String(localized: "Inbox")
        case .sent: String(localized: "Sent")
        case .drafts: String(localized: "Drafts")
        case .trash: String(localized: "Trash")
        case .archive: String(localized: "Archive")
        case .junk: String(localized: "Junk")
        case .other: name
        }
    }

    var icon: String {
        switch role {
        case .inbox: "inbox"
        case .sent: "send"
        case .drafts: "file-pen"
        case .trash: "trash"
        case .archive: "archive"
        case .junk: "octagon-alert"
        case .other: "folder"
        }
    }
}
