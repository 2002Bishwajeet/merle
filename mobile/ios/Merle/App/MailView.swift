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
        .toast($list.toast) { toast in
            if let draft = toast.draft { takeBack(draft) } else { Task { await list.undo(toast) } }
        }
        .fullScreenCover(item: $composer) { composer in ComposeView(composer: composer) { ended(composer, $0) } }
        .task { await goOn() }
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
                try await show(list.mail.draft(thread, in: folder, at: message))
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
        Task {
            do { try await show(begin()) } catch { list.toast = Toast(text: error.words) }
        }
    }

    /// Opens the message `draft`, which was just handed over: that it isn't sent any more goes without saying.
    private func takeBack(_ draft: UInt64) {
        list.toast = nil
        Task {
            do { try await show(list.mail.draft(draft), isUndone: true) } catch { list.toast = Toast(text: error.words) }
        }
    }

    private func show(_ writing: Writing, isUndone: Bool = false) async throws {
        let opened = try await Composer(writing, mail: list.mail)
        // A forward that had to get its files comes late: it never takes the place of what is being written now.
        guard composer == nil else { return }
        opened.refusal = session.forget(opened.draft.id)
        if isUndone { opened.isTakenBack = false }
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

    private func ended(_ composer: Composer, _ ending: Composer.Ending) {
        unfinished = nil
        switch ending {
        case .sent(let leaves): session.handedOver(composer.draft.id, leaves: leaves)
        case .scheduled(let time):
            list.toast = Toast(text: String(localized: "Scheduled for \(time.inSentence)"), draft: composer.draft.id)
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
