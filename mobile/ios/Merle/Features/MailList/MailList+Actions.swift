import Foundation

/// What is done with conversations, one or many: one change, said in one toast with one Undo.
extension MailList {
    func act(_ action: ListAction, on chosen: [Chosen]) async {
        await attempt(words(for: action, with: chosen)) { try await take(action, chosen) }
    }

    /// Puts `chosen` off. The sheet the time was picked in stays open and says why when it is refused.
    func snooze(_ chosen: [Chosen], until: Date) async throws {
        let action = ListAction.snooze(until: until)
        try await change(words(for: action, with: chosen)) { try await take(action, chosen) }
        wakeSnoozed()
    }

    /// Selecting ends with what the rows were selected for, once it is done.
    private func take(_ action: ListAction, _ chosen: [Chosen]) async throws -> Undoable {
        let change = try await mail.act(action, on: chosen)
        selected.subtract(chosen)
        return change
    }

    func unsnooze(_ chosen: Chosen) async {
        await attempt(String(localized: "Back in \(title(of: chosen.folder))")) { try await mail.unsnooze(chosen) }
        wakeSnoozed()
    }

    /// Does what a swipe or a button asks for, or first asks when or where to.
    func perform(_ action: RowAction, on chosen: [Chosen]) {
        switch action {
        case .archive: Task { await act(.archive, on: chosen) }
        case .delete: Task { await act(.trash, on: chosen) }
        case .read: Task { await act(.read(read: hasUnread(chosen)), on: chosen) }
        case .star: Task { await act(.star(starred: !areStarred(chosen)), on: chosen) }
        case .snooze, .move: asked = Asked(action: action, chosen: chosen)
        case .nothing: break
        }
    }

    /// Whether any is unread, as far as the rows near the screen tell.
    func hasUnread(_ chosen: some Collection<Chosen>) -> Bool { chosen.contains { rows[$0]?.unread ?? true } }
    func areStarred(_ chosen: some Collection<Chosen>) -> Bool { chosen.allSatisfy { rows[$0]?.starred == true } }

    func can(_ action: RowAction, _ chosen: some Collection<Chosen>) -> Bool {
        let places = folders(of: chosen)
        return switch action {
        case .archive: places.allSatisfy(\.canArchive)
        case .delete: places.allSatisfy(\.canTrash)
        case .snooze: places.allSatisfy(\.canSnooze)
        case .move: !movable(chosen).isEmpty
        case .read, .star: true
        case .nothing: false
        }
    }

    func canJunk(_ chosen: some Collection<Chosen>) -> Bool { folders(of: chosen).allSatisfy { $0.canMove && $0.role != .junk } }
    func canUnjunk(_ chosen: some Collection<Chosen>) -> Bool { folders(of: chosen).allSatisfy { $0.role == .junk } }

    /// What `action` is called for `chosen`.
    func title(of action: RowAction, for chosen: some Collection<Chosen>) -> String {
        switch action {
        case .archive: String(localized: "Archive")
        case .delete: String(localized: "Delete")
        case .snooze: String(localized: "Snooze")
        case .move: String(localized: "Move")
        case .read: hasUnread(chosen) ? String(localized: "Mark read") : String(localized: "Mark unread")
        case .star: areStarred(chosen) ? String(localized: "Remove star") : String(localized: "Star")
        case .nothing: String(localized: "Nothing")
        }
    }

    func folders(of chosen: some Collection<Chosen>) -> [Folder] {
        let ids = Set(chosen.map(\.folder))
        return folders.filter { ids.contains($0.id) }
    }

    /// Where all of `chosen` can go: to the Inbox's tabs from an Inbox, and to the other folders of their account.
    func movable(_ chosen: some Collection<Chosen>) -> Destinations {
        let from = folders(of: chosen)
        guard from.allSatisfy(\.canMove) else { return Destinations(tabs: [], folders: []) }
        let accounts = Set(from.map(\.account))
        return Destinations(
            tabs: tabs.count > 1 && from.allSatisfy { $0.role == .inbox } ? tabs : [],
            folders: accounts.count == 1 ? folders.filter { accounts.contains($0.account) && !(from.count == 1 && from.contains($0)) } : []
        )
    }

    func title(of folder: UInt64) -> String { folders.first { $0.id == folder }?.title ?? String(localized: "Inbox") }

    /// "Archived" for one conversation, "200 archived" for more.
    private func words(for action: ListAction, with chosen: [Chosen]) -> String {
        let count = chosen.count
        let isOne = count == 1
        func moved(to place: String) -> String { isOne ? String(localized: "Moved to \(place)") : String(localized: "\(count) moved to \(place)") }
        return switch action {
        case .archive: isOne ? String(localized: "Archived") : String(localized: "\(count) archived")
        case .trash: moved(to: String(localized: "Trash"))
        case .junk: moved(to: String(localized: "Junk"))
        case .notJunk:
            if folders(of: chosen).allSatisfy({ $0.role == .junk }) {
                moved(to: String(localized: "Inbox"))
            } else {
                isOne ? String(localized: "Marked as not junk") : String(localized: "\(count) marked as not junk")
            }
        case .move(let folder): moved(to: title(of: folder))
        case .file(let tab): moved(to: tabs.first { $0.id == tab }?.name ?? "")
        case .snooze(let until):
            isOne ? String(localized: "Snoozed until \(until.inSentence)") : String(localized: "\(count) snoozed until \(until.inSentence)")
        case .read(let read):
            switch (read, isOne) {
            case (true, true): String(localized: "Marked as read")
            case (true, false): String(localized: "\(count) marked as read")
            case (false, true): String(localized: "Marked as unread")
            case (false, false): String(localized: "\(count) marked as unread")
            }
        case .star(let starred):
            switch (starred, isOne) {
            case (true, true): String(localized: "Starred")
            case (true, false): String(localized: "\(count) starred")
            case (false, true): String(localized: "Star removed")
            case (false, false): String(localized: "Star removed from \(count)")
            }
        }
    }
}
