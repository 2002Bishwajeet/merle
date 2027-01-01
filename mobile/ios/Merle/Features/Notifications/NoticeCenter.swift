/// Where the system keeps and shows Merle's notifications.
@MainActor
protocol NoticeCenter: AnyObject {
    /// Has what a notification that was tapped is about shown.
    var open: (NoticeTarget) -> Void { get set }
    func permission() async -> NoticePermission
    /// Asks whether Merle may show them, which the system does once.
    func ask() async -> NoticePermission
    func show(_ raised: [Raised])
    func takeAway(_ ids: [String])
    /// Takes away all of an account's.
    func takeAway(of account: UInt64) async
}

enum NoticePermission { case notAsked, allowed, refused }
