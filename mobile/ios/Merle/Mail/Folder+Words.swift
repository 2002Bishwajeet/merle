import SwiftUI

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

    /// "14 unread, updated 08:49".
    var status: String {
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
