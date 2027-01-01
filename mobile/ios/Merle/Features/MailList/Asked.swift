import Foundation

/// Conversations to snooze or move, once a time or a place is chosen.
struct Asked: Identifiable {
    let id = UUID()
    let action: RowAction
    let chosen: [Chosen]
    /// The usual times were offered already.
    var picksDate = false
}
