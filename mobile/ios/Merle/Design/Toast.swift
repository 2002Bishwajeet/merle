import Foundation

/// What the app just did, and what Undo takes back where it can.
struct Toast {
    let id = UUID()
    let text: String
    /// It is still being done: this stays until something else is said.
    var isWorking = false
    var change: Undoable?
    /// The message handed over to be sent that Undo opens again.
    var draft: UInt64?
    /// When that goes out, unless Undo comes first.
    var leaves: Date?

    func canUndo(at time: Date) -> Bool { change != nil || draft != nil && leaves.map { $0 > time } ?? true }

    /// "Sending in 9 s".
    func words(at time: Date) -> String {
        guard let leaves, leaves > time else { return text }
        return String(localized: "Sending in \(max(1, Int(leaves.timeIntervalSince(time)))) s")
    }

    /// How long it stays. A debug build started with `-toast 60` leaves the UI tests time on a busy Mac.
    static var seconds: Double {
        #if DEBUG
        max(6, UserDefaults.standard.double(forKey: "toast"))
        #else
        6
        #endif
    }
}
