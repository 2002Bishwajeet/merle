import Foundation

/// What the app just did, and the change to take back where there is one.
struct Toast {
    let id = UUID()
    let text: String
    var change: Undoable?
}
