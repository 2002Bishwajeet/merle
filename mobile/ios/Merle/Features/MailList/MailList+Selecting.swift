import Foundation

/// Selecting, which ends with its last row, with leaving the mailbox or the tab, and once something was done.
extension MailList {
    var isSelecting: Bool { !selected.isEmpty }

    func select(_ chosen: Chosen) { selected.insert(chosen) }

    func toggle(_ chosen: Chosen) {
        if selected.remove(chosen) == nil { selected.insert(chosen) }
    }

    func selectAll() { selected = Set(lines.lazy.compactMap(\.id.thread)) }

    func stopSelecting() { selected = [] }
}
