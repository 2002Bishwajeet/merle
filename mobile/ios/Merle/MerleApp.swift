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

/// The list, what is opened from it, and the toast over both.
struct RootView: View {
    @Bindable var list: MailList
    @State private var path: [UInt64] = []
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        NavigationStack(path: $path) {
            MailListView(list: list) { path.append($0) }
                .background(SwipeBack())
                .navigationDestination(for: UInt64.self) { thread in
                    if let mail = list.mail, let folder = list.folder {
                        ReaderView(reader: Reader(thread: thread, folder: folder, mail: mail), list: list)
                    }
                }
        }
        .overlay(alignment: .bottom) {
            if let toast = list.toast {
                ToastView(toast: toast) { Task { await list.undo(toast) } }
                    .padding(EdgeInsets(top: 0, leading: 24, bottom: 76, trailing: 24))
                    .transition(reduceMotion ? .opacity : .opacity.combined(with: .offset(y: 12)))
                    .id(toast.id)
                    .task {
                        AccessibilityNotification.Announcement(toast.text).post()
                        try? await Task.sleep(for: .seconds(6))
                        if !Task.isCancelled, list.toast?.id == toast.id { list.toast = nil }
                    }
            }
        }
        .animation(.easeOut(duration: 0.18), value: list.toast?.id)
    }
}
