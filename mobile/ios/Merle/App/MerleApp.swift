import SwiftUI

@main
struct MerleApp: App {
    @State private var list = MailList()

    var body: some Scene {
        WindowGroup {
            RootView(list: list)
                .tint(.cta)
                .task { await list.load() }
        }
    }
}
