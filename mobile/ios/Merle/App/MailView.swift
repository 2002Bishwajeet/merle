import SwiftUI

/// The mailboxes with the list over them, what is opened from it, the message being written, and the toast over the mail.
struct MailView: View {
    let list: MailList
    @Bindable var session: Session
    /// The way back from the list is to the mailboxes, which the swipe from the side shows.
    @State private var path: [Page] = [.list]

    private enum Page: Hashable {
        case list
        case conversation(Place)
        case tabs
        case tab(String)
        case settings(SettingsPage)
    }

    private struct Place: Hashable {
        let thread: UInt64
        let folder: Folder
        /// The email to open the conversation at, if it isn't the newest.
        let message: UInt64?
    }

    var body: some View {
        NavigationStack(path: $path) {
            MailboxesView(list: list, showMail: { path = [.list] }, openTabs: { path = [.tabs] })
                .navigationDestination(for: Page.self) { page in
                switch page {
                case .list:
                    MailListView(
                        list: list,
                        session: session,
                        open: open,
                        compose: compose,
                        openDraft: { draft in write { try await list.mail.draft(draft) } },
                        openFound: open,
                        openSettings: { path.append(.settings(.all)) }
                    )
                case .conversation(let place):
                    ReaderView(reader: Reader(thread: place.thread, folder: place.folder, at: place.message, mail: list.mail), list: list, session: session) { message, kind in
                        answer(message, kind, of: place.folder.account)
                    }
                case .tabs: TabsView(list: list) { path.append(.tab($0)) }
                case .tab(let id): TabPage(id: id, list: list, showMail: show)
                case .settings(let page):
                    SettingsPageView(page: page, list: list, session: session, open: { path.append(.settings($0)) }, openTabs: { path.append(.tabs) })
                }
            }
        }
        .toast($session.toast) { toast in Task { await session.undo(toast) } }
        .fullScreenCover(item: $session.composer) { ComposeView(composer: $0, session: session) }
        .fullScreenCover(item: $session.adding) { SignInView(signIn: $0, session: session) }
        .task { if session.wanted == nil { await session.goOn() } }
        .onChange(of: session.wanted, initial: true) { if let wanted = session.wanted { Task { await show(wanted) } } }
    }

    /// What a notification that was tapped is about, in place of what is open.
    private func show(_ wanted: NoticeTarget) async {
        session.wanted = nil
        await session.composer?.close()
        // It couldn't be kept, and says so.
        guard session.composer == nil else { return }
        session.adding = nil
        UIApplication.shared.closeSheets()
        list.stopSelecting()
        list.search.isOpen = false
        await list.refresh()
        if let email = wanted.email, let folder = await list.folder(of: email) {
            await UIApplication.shared.settle()
            path = [.list, .conversation(Place(thread: email.thread, folder: folder, message: email.message))]
        } else {
            path = [.list]
            await list.openInbox(of: list.accounts.first { $0.id == wanted.account }?.id ?? list.scope)
        }
    }

    /// The Inbox at `tab`.
    private func show(_ tab: String) {
        path = [.list]
        Task {
            await list.openInbox(of: list.scope)
            if let tab = list.tabs.first(where: { $0.id == tab }) { await list.choose(tab) }
        }
    }

    private func open(_ chosen: Chosen) {
        if let folder = list.folders.first(where: { $0.id == chosen.folder }) { open(chosen.thread, in: folder) }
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
        guard folder.role == .drafts else { return path.append(.conversation(place)) }
        Task {
            do {
                try await session.show(list.mail.draft(thread, in: folder, at: message))
            } catch {
                // One that can't be edited here can still be read.
                list.toast = Toast(text: error.words)
                path.append(.conversation(place))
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
