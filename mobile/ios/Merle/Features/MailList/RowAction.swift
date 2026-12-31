import SwiftUI

/// What a swipe over a row can be set to do. Whatever it is, the bar for selected rows and VoiceOver's actions have it too.
enum RowAction: String, CaseIterable {
    case archive, delete, snooze, move, read, star, nothing

    var icon: ImageResource {
        switch self {
        case .archive: .archive
        case .delete: .trash
        case .snooze: .alarmClock
        case .move: .folderInput
        case .read: .mailOpen
        case .star: .star
        case .nothing: .close
        }
    }
}
