import BackgroundTasks

/// The time the system gives the app in the background now and then, named in Info.plist too. It keeps one at a time.
enum BackgroundCheck {
    static let id = "email.merle.ios.refresh"

    static func schedule(at time: Date?) {
        guard let time else { return BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: id) }
        let request = BGAppRefreshTaskRequest(identifier: id)
        request.earliestBeginDate = time
        // Refused where background refresh is turned off, and in the simulator: mail comes when the app is opened then.
        try? BGTaskScheduler.shared.submit(request)
    }
}
