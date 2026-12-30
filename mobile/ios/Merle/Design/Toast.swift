import Foundation

/// What the app just did, and the change to take back where there is one.
struct Toast {
    let id = UUID()
    let text: String
    var change: Undoable?

    /// How long it stays. A debug build started with `-toast 60` leaves the UI tests time on a busy Mac.
    static var seconds: Double {
        #if DEBUG
        max(6, UserDefaults.standard.double(forKey: "toast"))
        #else
        6
        #endif
    }
}
