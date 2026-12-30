import Foundation

/// What was chosen in the reader's More sheet.
enum MoreChoice: Equatable {
    case answer(AnswerKind)
    case snooze(Date)
    case move(Folder)
    case markUnread
    case unsubscribe
    case junk
    case notJunk
    case print
}
