import SwiftUI

@main
struct MerleApp: App {
    @State private var session: Session
    private let cover = Cover()
    @Environment(\.scenePhase) private var scenePhase

    init() {
        let session = Session()
        // Before the app has started, or the tap that starts it is lost.
        session.notices.open = { [weak session] in session?.wanted = $0 }
        #if DEBUG
        // Started with `-checks YES`, it looks for new mail as soon as the system is asked for that, for the UI tests.
        if UserDefaults.standard.bool(forKey: "checks") {
            session.schedule = { [weak session] _ in
                guard let session, session.checking == nil else { return }
                let time = UIApplication.shared.beginBackgroundTask()
                Task {
                    await session.check()
                    UIApplication.shared.endBackgroundTask(time)
                }
            }
        }
        #endif
        _session = State(initialValue: session)
    }

    var body: some Scene {
        WindowGroup {
            RootView(session: session).task { await session.load() }
        }
        .onChange(of: scenePhase, initial: true) { session.isOnScreen(scenePhase != .background) }
        .backgroundTask(.appRefresh(BackgroundCheck.id)) { await session.check() }
    }
}
