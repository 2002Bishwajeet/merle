import SwiftUI

/// The list, what is opened from it, and the toast over both.
struct MailView: View {
    @Bindable var list: MailList
    let session: Session
    @State private var path: [Place] = []

    private struct Place: Hashable {
        let thread: UInt64
        let folder: Folder
    }

    var body: some View {
        NavigationStack(path: $path) {
            MailListView(list: list, session: session) { thread in
                if let folder = list.folder { path.append(Place(thread: thread, folder: folder)) }
            }
            .navigationDestination(for: Place.self) { place in
                ReaderView(reader: Reader(thread: place.thread, folder: place.folder, mail: list.mail), list: list)
            }
        }
        .toast($list.toast) { toast in Task { await list.undo(toast) } }
    }
}
