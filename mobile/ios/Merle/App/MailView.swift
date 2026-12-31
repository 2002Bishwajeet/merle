import SwiftUI

/// The list, what is opened from it, the message being written, and the toast over the mail.
struct MailView: View {
    let list: MailList
    @Bindable var session: Session
    @State private var path: [Place] = []

    private struct Place: Hashable {
        let thread: UInt64
        let folder: Folder
        /// The email to open the conversation at, if it isn't the newest.
        let message: UInt64?
    }

    var body: some View {
        NavigationStack(path: $path) {
            MailListView(
                list: list,
                session: session,
                open: { thread in if let folder = list.folder { open(thread, in: folder) } },
                compose: compose,
                openDraft: { draft in write { try await list.mail.draft(draft) } },
                openFound: open
            )
            .navigationDestination(for: Place.self) { place in
                ReaderView(reader: Reader(thread: place.thread, folder: place.folder, at: place.message, mail: list.mail), list: list, session: session) { message, kind in
                    answer(message, kind, of: place.folder.account)
                }
            }
        }
        .toast($session.toast) { toast in Task { await session.undo(toast) } }
        .fullScreenCover(item: $session.composer) { ComposeView(composer: $0, session: session) }
        .task { await session.goOn() }
    }

    private func open(_ found: FoundEmail) {
        guard let folder = list.folders.first(where: { $0.id == found.folder }) else { return }
        guard let place = found.opens else {
            return list.toast = Toast(text: String(localized: "This one is still on the server. It opens once \(folder.title) has it on this iPhone."))
        }
        Task { await list.search.remember() }
        open(place.thread, in: folder, at: place.message)
    }

    private func open(_ thread: UInt64, in folder: Folder, at message: UInt64? = nil) {
        let place = Place(thread: thread, folder: folder, message: message)
        guard folder.role == .drafts else { return path.append(place) }
        Task {
            do {
                try await session.show(list.mail.draft(thread, in: folder, at: message))
            } catch {
                // One that can't be edited here can still be read.
                list.toast = Toast(text: error.words)
                path.append(place)
            }
        }
    }

    // MARK: Writing

    private func compose() { write { try await list.mail.write(from: list.account.id) } }

    private func answer(_ message: UInt64, _ kind: AnswerKind, of account: UInt64) {
        write {
            let slow = Task {
                try await Task.sleep(for: .milliseconds(500))
                list.toast = Toast(text: String(localized: "Getting the attachments"))
            }
            defer { slow.cancel() }
            return try await list.mail.answer(message, kind, of: account)
        }
    }

    private func write(_ begin: @escaping () async throws -> Writing) {
        Task { await session.write(begin) }
    }
}
