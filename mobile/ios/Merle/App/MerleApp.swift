import SwiftUI

@main
struct MerleApp: App {
    @State private var session = Session()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            RootView(session: session)
                .tint(.cta)
                .task { await session.load() }
        }
        .onChange(of: scenePhase, initial: true) { session.isOnScreen(scenePhase != .background) }
    }
}
