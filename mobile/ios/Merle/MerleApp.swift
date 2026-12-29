import SwiftUI

@main
struct MerleApp: App {
    @State private var inbox = Inbox()

    var body: some Scene {
        WindowGroup {
            InboxView(inbox: inbox)
                .tint(.accent)
                .task { await inbox.load() }
        }
    }
}
