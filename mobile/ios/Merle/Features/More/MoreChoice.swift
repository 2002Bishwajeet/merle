import Foundation

/// What was chosen in the reader's More sheet.
enum MoreChoice: Equatable {
    case answer(AnswerKind)
    /// It was, which leaves the reader.
    case snoozed
    case move(ListAction)
    case markUnread
    case unsubscribe
    case junk
    case notJunk
    case print
}
