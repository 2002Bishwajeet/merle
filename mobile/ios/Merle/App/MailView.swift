import SwiftUI

/// The list, what is opened from it, the message being written, and the toast over the mail.
struct MailView: View {
    @Bindable var list: MailList
    let session: Session
    @State private var path: [Place] = []
    @State private var composer: Composer?
    /// The message being written, to go on with after the app was ended.
    @AppStorage("writing") private var unfinished: Int?

    private struct Place: Hashable {
        let thread: UInt64
        let folder: Folder
    }

    var body: some View {
        NavigationStack(path: $path) {
            MailListView(list: list, session: session, open: open, compose: compose) { draft, refusal in
                session.forget(draft)
                write(refusal: refusal) { try await list.mail.draft(draft) }
            }
            .navigationDestination(for: Place.self) { place in
                ReaderView(reader: Reader(thread: place.thread, folder: place.folder, mail: list.mail), list: list) { message, kind in
                    answer(message, kind, of: place.folder.account)
                }
            }
        }
        .toast($list.toast) { toast in Task { await list.undo(toast) } }
        .fullScreenCover(item: $composer) { ComposeView(composer: $0, ended: ended) }
        .task { await goOn() }
    }

    private func open(_ thread: UInt64) {
        guard let folder = list.folder else { return }
        guard folder.role == .drafts else { return path.append(Place(thread: thread, folder: folder)) }
        Task {
            do {
                try await show(list.mail.draft(thread, in: folder))
            } catch {
                // One that can't be edited here can still be read.
                list.toast = Toast(text: error.words)
                path.append(Place(thread: thread, folder: folder))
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

    private func write(refusal: String? = nil, _ begin: @escaping () async throws -> Writing) {
        Task {
            do { try await show(begin(), refusal: refusal) } catch { list.toast = Toast(text: error.words) }
        }
    }

    private func show(_ writing: Writing, refusal: String? = nil) async throws {
        let opened = try await Composer(writing, mail: list.mail, refusal: refusal)
        list.toast = nil
        unfinished = Int(clamping: opened.draft.id)
        composer = opened
    }

    private func goOn() async {
        guard let id = unfinished else { return }
        unfinished = nil
        // Gone when nothing had been written in it yet.
        if let writing = try? await list.mail.draft(UInt64(clamping: id)) { try? await show(writing) }
    }

    private func ended(_ ending: Composer.Ending) {
        unfinished = nil
        switch ending {
        case .sent:
            let waits = if case .waiting = session.link { true } else { false }
            list.toast = Toast(text: waits ? String(localized: "It goes out once you're online") : String(localized: "Sending"))
        case .inDrafts: list.toast = Toast(text: String(localized: "Saved in Drafts"))
        case .gone: break
        }
        Task {
            // Only now, so that its "Sent" comes after "Sending".
            await list.mail.wake()
            await list.refresh()
        }
    }
}
