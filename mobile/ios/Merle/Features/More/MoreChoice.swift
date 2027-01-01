import Foundation

/// What was chosen in the reader's More menu.
enum MoreChoice: Equatable {
    case answer(AnswerKind)
    case snooze(Date)
    /// A time of one's own, and where to move it: each in a sheet.
    case pickDate, pickPlace
    case markUnread
    case unsubscribe
    case junk
    case notJunk
    case print
}
