import SwiftUI

extension Folder {
    /// Whether its mail can go to another folder or be called junk: what is unfinished can't.
    var canMove: Bool { role != .drafts }

    /// Whether its mail can be put off: what is unfinished, thrown out or junk can't.
    var canSnooze: Bool { ![.drafts, .trash, .junk].contains(role) }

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

    /// "14 unread, updated 08:49".
    var status: String { Self.status(unread: unread, updated: updated) }

    static func status(unread: UInt64, updated: Date?) -> String {
        let unread = unread == 0 ? String(localized: "All read") : String(localized: "\(unread) unread")
        guard let updated else { return unread }
        let time = Calendar.current.isDateInToday(updated) ? updated.formatted(date: .omitted, time: .shortened) : updated.shortDay
        return String(localized: "\(unread), updated \(time)")
    }

    var icon: ImageResource {
        switch role {
        case .inbox: .inbox
        case .sent: .send
        case .drafts: .filePen
        case .trash: .trash
        case .archive: .archive
        case .junk: .octagonAlert
        case .other: .folder
        }
    }
}
