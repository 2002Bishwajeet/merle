import Foundation
import Observation

/// A mailbox as the list shows it: its lines from top to bottom, and the rows near the ones on screen.
@MainActor @Observable
final class MailList {
    /// How many rows are asked for at once, and how far from the row on screen they are kept: 200 at most, which is
    /// also the most a store answers at once.
    nonisolated static let page = 50
    nonisolated static let kept = 100

    let mail: Mail
    let account: MailAccount
    let search: Search
    private(set) var folders: [Folder] = []
    private(set) var tabs: [InboxTab] = []
    private(set) var folder: Folder? { didSet { search.folder = folder } }
    private(set) var tab: InboxTab?
    /// False until `lines` are this mailbox's own.
    private(set) var isRead = false
    private(set) var lines: [Line] = []
    private(set) var rows: [UInt64: ThreadSummary] = [:]
    /// In Drafts, those that only this phone has.
    private(set) var draftsHere: [ThreadSummary] = []
    private(set) var scheduled: [ScheduledMessage] = []
    /// Whether Scheduled is shown in place of `folder`.
    private(set) var isScheduledOpen = false
    var toast: Toast?
    /// The lines on screen, for the way back from a search.
    @ObservationIgnored var onScreen: Set<Line.ID> = []

    private var loading: Set<UInt64> = []
    @ObservationIgnored private(set) var waking: Task<Void, Never>?

    init(mail: Mail, account: MailAccount) {
        self.mail = mail
        self.account = account
        search = Search(mail: mail)
    }

    func choose(_ folder: Folder) async {
        self.folder = folder
        isScheduledOpen = false
        await startOver()
    }

    func openScheduled() async {
        isScheduledOpen = true
        await refresh()
    }

    func choose(_ tab: InboxTab) async {
        self.tab = tab
        await startOver()
    }

    private func startOver() async {
        isRead = false
        lines = []
        rows = [:]
        draftsHere = []
        await refresh()
    }

    /// Loads the rows around the one at `position`, and lets go of those far from it.
    func show(_ position: Int) async {
        guard let folder else { return }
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
            toast = Toast(text: error.words)
        }
    }

    /// The line at the top of the screen; nil while that is the first.
    var top: Line.ID? {
        let top = lines.first { onScreen.contains($0.id) }?.id
        return top == lines.first?.id ? nil : top
    }

    private func threads(_ positions: Range<Int>) -> [UInt64] {
        lines[positions.clamped(to: lines.indices)].compactMap { line in
            if case .thread(let id) = line.id { id } else { nil }
        }
    }

    /// Reads everything shown again: the mailboxes, the list, the rows held and those of a search. Opens on the Inbox.
    func refresh() async {
        await refreshList()
        await search.found?.refresh()
    }

    private func refreshList() async {
        let (shown, chosen, held) = (folder?.id, tab?.id, Array(rows.keys))
        do {
            scheduled = try await mail.scheduled()
            let folders = try await mail.folders()
            let tabs = try await mail.tabs()
            let folder = folders.first { $0.id == shown } ?? folders.first { $0.role == .inbox } ?? folders.first
            let tab = tabs.first { $0.id == chosen } ?? tabs.first
            guard let folder else { return }
            let lines = try await mail.lines(of: folder, tab: tab)
            let found = try await mail.threads(held, in: folder)
            let drafts = folder.role == .drafts ? try await mail.draftsHere(folder.account) : []
            // Another mailbox was chosen meanwhile, which reads its own.
            guard shown == self.folder?.id, chosen == self.tab?.id else { return }
            self.folders = folders
            self.tabs = tabs
            self.folder = folder
            self.tab = tab
            self.lines = lines
            draftsHere = drafts
            isRead = true
            for id in held { rows[id] = nil }
            for row in found { rows[row.id] = row }
        } catch {
            toast = Toast(text: error.words)
        }
    }

    func archive(_ thread: UInt64, in folder: Folder) async {
        await move(String(localized: "Archived")) { try await mail.archive(thread, in: folder) }
    }

    func trash(_ thread: UInt64, in folder: Folder) async {
        await move(String(localized: "Moved to Trash")) { try await mail.trash(thread, in: folder) }
    }

    func move(_ thread: UInt64, in folder: Folder, to other: Folder) async {
        await move(String(localized: "Moved to \(other.title)")) { try await mail.move(thread, in: folder, to: other) }
    }

    func junk(_ thread: UInt64, in folder: Folder) async {
        await move(String(localized: "Moved to Junk")) { try await mail.junk(thread, in: folder) }
    }

    func notJunk(_ thread: UInt64, in folder: Folder) async {
        let done = folder.role == .junk ? String(localized: "Moved to Inbox") : String(localized: "Marked as not junk")
        await move(done) { try await mail.notJunk(thread, in: folder) }
    }

    func snooze(_ thread: UInt64, in folder: Folder, until: Date) async {
        await move(String(localized: "Snoozed until \(until.inSentence)")) { try await mail.snooze(thread, in: folder, until: until) }
        wakeSnoozed()
    }

    /// Brings back what was snoozed until now, and then each conversation as its time comes.
    func wakeSnoozed() {
        waking?.cancel()
        waking = Task { [weak self] in
            var hasFailed = false
            while !Task.isCancelled {
                var next = Date.now.addingTimeInterval(60)
                do {
                    guard let due = try await self?.wakeDue() else { return }
                    (next, hasFailed) = (due, false)
                } catch {
                    // Said once, not again each minute it is tried.
                    if !hasFailed { self?.toast = Toast(text: error.words) }
                    hasFailed = true
                }
                try? await Task.sleep(for: .seconds(max(next.timeIntervalSinceNow, 1)))
            }
        }
    }

    private func wakeDue() async throws -> Date? {
        let next = try await mail.wakeSnoozed()
        await refresh()
        return next
    }

    func move(_ done: String, _ move: () async throws -> Undoable) async {
        do {
            let change = try await move()
            toast = Toast(text: done, change: change.canUndo() ? change : nil)
        } catch {
            toast = Toast(text: error.words)
        }
        await refresh()
    }

    /// Sends a scheduled message at another time.
    func reschedule(_ draft: UInt64, at time: Date) async {
        do {
            try await mail.send(draft, at: time)
            toast = Toast(text: String(localized: "Scheduled for \(time.inSentence)"))
        } catch {
            toast = Toast(text: error.words)
        }
        await refresh()
    }

    func deleteScheduled(_ draft: UInt64) async {
        do {
            try await mail.deleteScheduled(draft)
            toast = Toast(text: String(localized: "Message deleted"))
        } catch {
            toast = Toast(text: error.words)
        }
        await refresh()
    }

    func undo(_ toast: Toast) async {
        guard let change = toast.change else { return }
        self.toast = nil
        do {
            try await mail.undo(change)
        } catch {
            self.toast = Toast(text: error.words)
        }
        await refresh()
        // It may be snoozed again until an earlier time.
        wakeSnoozed()
    }
}
