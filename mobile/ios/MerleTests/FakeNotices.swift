@testable import Merle

/// The system's notifications, as far as Merle sees them.
@MainActor
final class FakeNotices: NoticeCenter {
    var open: (NoticeTarget) -> Void = { _ in }
    var allowed: NoticePermission
    /// What the user answers when asked.
    var answer = NoticePermission.allowed
    private(set) var asked = 0
    private(set) var shown: [Raised] = []
    private(set) var takenAway: [String] = []
    /// What happens while the system is asked, and before it says what is allowed.
    var asking: () async -> Void = {}
    var looking: () async -> Void = {}

    init(_ allowed: NoticePermission = .allowed) { self.allowed = allowed }

    func permission() async -> NoticePermission {
        let now = allowed
        await looking()
        return now
    }

    func ask() async -> NoticePermission {
        asked += 1
        await asking()
        if allowed == .notAsked { allowed = answer }
        return allowed
    }

    func show(_ raised: [Raised]) { shown += raised }

    func takeAway(_ ids: [String]) {
        takenAway += ids
        shown.removeAll { ids.contains($0.id) }
    }

    func takeAway(of account: UInt64) async { shown.removeAll { $0.target.account == account } }
}
