import SwiftUI

/// The list, what is opened from it, and the toast over both.
struct RootView: View {
    @Bindable var list: MailList
    @State private var path: [UInt64] = []

    var body: some View {
        NavigationStack(path: $path) {
            MailListView(list: list) { path.append($0) }
                .navigationDestination(for: UInt64.self) { thread in
                    if let mail = list.mail, let folder = list.folder {
                        ReaderView(reader: Reader(thread: thread, folder: folder, mail: mail), list: list)
                    }
                }
        }
        .toast($list.toast) { toast in Task { await list.undo(toast) } }
    }
}
