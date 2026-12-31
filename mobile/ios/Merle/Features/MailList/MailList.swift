import Foundation
import Observation
import UIKit

/// A mailbox as the list shows it: its lines from top to bottom, and the rows near the ones on screen.
@MainActor @Observable
final class MailList {
    /// How many rows are asked for at once, and how far from the row on screen they are kept: 200 at most, which is
    /// also the most a store answers at once.
    nonisolated static let page = 50
    nonisolated static let kept = 100

    /// Mail, or what waits for its time in its place.
    enum Place { case mail, snoozed, scheduled }

    let mail: Mail
    let search: Search
    var accounts: [MailAccount]
    /// The photos chosen for them.
    private(set) var photos: [UInt64: UIImage] = [:]
    /// The account whose mail is shown; nil for all of them.
    private(set) var scope: UInt64?
    private(set) var folders: [Folder] = []
    private(set) var tabs: [InboxTab] = []
    /// Nil for the Inbox of every account.
    private(set) var folder: Folder? { didSet { search.folder = folder } }
    private(set) var tab: InboxTab?
    private(set) var place = Place.mail
    /// False until `lines` are this mailbox's own.
    private(set) var isRead = false
    /// How often everything was read again: whoever shows more of the mail than this list does reads it again too.
    private(set) var reads = 0
    private(set) var lines: [Line] = []
    private(set) var rows: [Chosen: ThreadSummary] = [:]
    /// The rows chosen to do something with, near the screen or not.
    var selected: Set<Chosen> = []
    /// The conversations something is being done with, until the list shows it.
    var acting: Set<Chosen> = []
    var isActing: Bool { !acting.isEmpty }
    /// What a time or a place is being chosen for.
    var asked: Asked?
    /// In Drafts, those that only this phone has.
    private(set) var draftsHere: [ThreadSummary] = []
    /// While they are shown.
    private(set) var snoozed: [SnoozedThread] = []
    var snoozedCount: Int { folders.reduce(0) { scope == nil || $1.account == scope ? $0 + Int(clamping: $1.snoozed) : $0 } }
    private(set) var scheduled: [ScheduledGroup] = []
    var scheduledCount: Int { scheduled.reduce(0) { $0 + $1.messages.count } }
    var toast: Toast?
    /// The lines on screen, for the way back from a search.
    @ObservationIgnored var onScreen: Set<Line.ID> = []

    private var loading: Set<Chosen> = []
    @ObservationIgnored private(set) var waking: Task<Void, Never>?

    init(mail: Mail, accounts: [MailAccount]) {
        self.mail = mail
        self.accounts = accounts
        scope = accounts.count > 1 ? nil : accounts.first?.id
        search = Search(mail: mail)
    }

    func readPhotos() async {
        do {
            let ids = accounts.map(\.id)
            photos = try await mail.settings { store in
                try Dictionary(uniqueKeysWithValues: ids.compactMap { id in try store.accountPhoto(account: id).flatMap(UIImage.init).map { (id, $0) } })
            }
        } catch {
            toast = Toast(text: error.words)
        }
    }

    func choose(_ folder: Folder) async {
        self.folder = folder
        await startOver()
    }

    /// Shows the Inbox of `account`, or without one that of every account.
    func openInbox(of account: UInt64?) async {
        scope = account
        folder = folders.first { $0.account == account && $0.role == .inbox }
        await startOver()
    }

    func open(_ place: Place) async {
        self.place = place
        selected = []
        await refresh()
    }

    func choose(_ tab: InboxTab) async {
        self.tab = tab
        await startOver()
    }

    private func startOver() async {
        place = .mail
        isRead = false
        lines = []
        rows = [:]
        draftsHere = []
        selected = []
        await refresh()
    }

    /// Loads the rows around the one at `position`, and lets go of those far from it.
    func show(_ position: Int) async {
        let showing = showing
        let first = position / Self.page * Self.page
        let wanted = threads(first..<first + Self.page).filter { rows[$0] == nil && !loading.contains($0) }
        guard !wanted.isEmpty else { return }
        loading.formUnion(wanted)
        defer { loading.subtract(wanted) }
        do {
            let found = try await mail.rows(wanted)
            guard showing == self.showing else { return }
            rows.merge(found) { $1 }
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

    private func threads(_ positions: Range<Int>) -> [Chosen] { lines[positions.clamped(to: lines.indices)].compactMap(\.id.thread) }

    private struct Showing: Equatable {
        let scope, folder: UInt64?
        let tab: String?
        let place: Place
    }

    private var showing: Showing { Showing(scope: scope, folder: folder?.id, tab: tab?.id, place: place) }

    /// Reads everything shown again: the mailboxes, the list, the rows held and those of a search. Opens on the Inbox.
    func refresh() async {
        await refreshList()
        await search.found?.refresh()
        reads += 1
    }

    private func refreshList() async {
        let (showing, held) = (showing, Array(rows.keys))
        do {
            let scheduled = try await mail.scheduled()
            let snoozed = showing.place == .snoozed ? try await mail.snoozed() : []
            let folders = try await mail.folders()
            let tabs = try await mail.tabs()
            let own = folders.filter { $0.account == showing.scope }
            let folder = folders.first { $0.id == showing.folder } ?? own.first { $0.role == .inbox } ?? own.first
            let tab = tabs.first { $0.id == showing.tab } ?? tabs.first
            guard folder != nil || showing.scope == nil else { return }
            let lines = try await mail.lines(of: folder, tab: tab)
            let found = try await mail.rows(held)
            let drafts = if let folder, folder.role == .drafts { try await mail.draftsHere(folder.account) } else { [ThreadSummary]() }
            // Another mailbox was chosen meanwhile, which reads its own.
            guard showing == self.showing else { return }
            self.scheduled = scheduled
            self.folders = folders
            self.snoozed = snoozed.filter { snoozed in
                showing.scope == nil || own.contains { $0.id == snoozed.folder }
            }
            self.tabs = tabs
            self.folder = folder
            self.tab = tab
            self.lines = lines
            draftsHere = drafts
            isRead = true
            for id in held { rows[id] = nil }
            rows.merge(found) { $1 }
            if isSelecting { selected.formIntersection(lines.lazy.compactMap(\.id.thread)) }
        } catch {
            toast = Toast(text: error.words)
        }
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

    /// Does `work`, then says that it is `done`, with Undo where it can be taken back.
    func change(_ done: String, _ work: () async throws -> Undoable?) async throws { await say(done, try await work()) }

    func say(_ done: String, _ change: Undoable?) async {
        toast = Toast(text: done, change: change?.canUndo() == true ? change : nil)
        await refresh()
    }

    /// The same, and says why when it can't be done.
    func attempt(_ done: String, _ work: () async throws -> Undoable?) async {
        do {
            try await change(done, work)
        } catch {
            toast = Toast(text: error.words)
            await refresh()
        }
    }

    /// Does `work`, and says `words` while it takes longer than a moment.
    func saying<T: Sendable>(_ words: String, _ work: () async throws -> T) async rethrows -> T {
        let slow = Task {
            try await Task.sleep(for: .milliseconds(300))
            if !Task.isCancelled, toast?.isWorking != true { toast = Toast(text: words, isWorking: true) }
        }
        defer {
            slow.cancel()
            if toast?.isWorking == true { toast = nil }
        }
        return try await work()
    }

    /// Only while `toast` is on screen: a second tap can come after it is undone.
    func undo(_ toast: Toast) async {
        guard let change = toast.change, toast.id == self.toast?.id else { return }
        self.toast = nil
        do {
            try await saying(String(localized: "Undoing…")) { try await mail.undo(change) }
        } catch {
            self.toast = Toast(text: error.words)
        }
        await refresh()
        // It may be snoozed again until an earlier time.
        wakeSnoozed()
    }
}
