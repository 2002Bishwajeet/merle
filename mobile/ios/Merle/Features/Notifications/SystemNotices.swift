import UserNotifications

/// The system's own notifications, one group for each account. What the lock screen shows of them is the system's setting.
@MainActor
final class SystemNotices: NSObject, NoticeCenter {
    var open: (NoticeTarget) -> Void = { _ in }
    private let center = UNUserNotificationCenter.current()

    override init() {
        super.init()
        center.delegate = self
    }

    func permission() async -> NoticePermission {
        switch await center.notificationSettings().authorizationStatus {
        case .notDetermined: .notAsked
        case .denied: .refused
        default: .allowed
        }
    }

    func ask() async -> NoticePermission {
        // It fails when they are refused, which is asked next.
        _ = try? await center.requestAuthorization(options: [.alert, .sound])
        return await permission()
    }

    func show(_ raised: [Raised]) {
        for notice in raised {
            let content = UNMutableNotificationContent()
            content.title = notice.title
            content.body = notice.body
            content.sound = notice.sound ? .default : nil
            content.threadIdentifier = String(notice.target.account)
            content.userInfo = notice.target.kept
            center.add(UNNotificationRequest(identifier: notice.id, content: content, trigger: nil))
        }
    }

    func takeAway(_ ids: [String]) { center.removeDeliveredNotifications(withIdentifiers: ids) }

    func takeAway(of account: UInt64) async {
        let shown = await center.deliveredNotifications().map(\.request)
        takeAway(shown.filter { $0.content.threadIdentifier == String(account) }.map(\.identifier))
    }
}

extension SystemNotices: UNUserNotificationCenterDelegate {
    /// Called on the main thread. Only the way with `done` starts the app at what was tapped.
    nonisolated func userNotificationCenter(
        _: UNUserNotificationCenter, didReceive response: UNNotificationResponse, withCompletionHandler done: @escaping () -> Void
    ) {
        let target = NoticeTarget(kept: response.notification.request.content.userInfo)
        MainActor.assumeIsolated { if let target { open(target) } }
        done()
    }
}
