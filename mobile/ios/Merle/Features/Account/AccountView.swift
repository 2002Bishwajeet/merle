import PhotosUI
import SwiftUI

/// One account: how others and this phone name and draw it, its servers, and the way to take it off this phone.
struct AccountView: View {
    let id: UInt64
    let list: MailList
    let session: Session
    let openServers: () -> Void
    @State private var name: AccountName
    @State private var picked: PhotosPickerItem?
    @State private var connection: Connection?
    @State private var removal: AccountRemoval?
    @State private var isRemoving = false
    @Environment(\.dismiss) private var dismiss

    private enum Connection: Equatable {
        case testing, works
        case failed(String)
    }

    init(id: UInt64, list: MailList, session: Session, openServers: @escaping () -> Void) {
        self.id = id
        self.list = list
        self.session = session
        self.openServers = openServers
        _name = State(initialValue: AccountName(of: id, session: session))
    }

    var body: some View {
        // Gone once it is removed, while the page slides away.
        if let account = list.accounts.first(where: { $0.id == id }) {
            CardPage(title: account.person.name, line: line(of: account)) {
                photo(of: account).padding(.top, 20)
                SignInField(label: "Name others see", prompt: account.person.email, capitals: .words, text: $name.typed)
                    .textContentType(.name)
                    .submitLabel(.done)
                    .padding(.top, 16)
                    .padding(.bottom, 12)
                Button(action: openServers) { CardRow(title: "Servers and password") }.buttonStyle(.plain)
                Color.line.frame(height: 1)
                test
                Color.line.frame(height: 1)
                remove(account)
            }
            .task { await attempt { try await name.load() } }
            .onChange(of: name.typed) { Task { await attempt { try await name.save() } } }
            .onChange(of: picked) {
                guard let picked else { return }
                Task { await attempt { try await use(picked) } }
            }
        }
    }

    /// "bea@example.org, updated 08:52".
    private func line(of account: MailAccount) -> String {
        guard let updated = list.inboxes(of: id).compactMap(\.updated).min() else { return account.person.email }
        return String(localized: "\(account.person.email), updated \(updated.formatted(date: .omitted, time: .shortened))")
    }

    // MARK: Its photo

    private func photo(of account: MailAccount) -> some View {
        let (hasPhoto, line) = (list.photos[id] != nil, Color.line)
        return AdaptiveStack(alignment: .center) {
            Avatar(account.person, photo: list.photos[id], size: 72)
            PhotosPicker(selection: $picked, matching: .images) {
                Text(hasPhoto ? "Change photo…" : "Add a photo…")
                    .font(.subheadline.weight(.medium))
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .frame(minHeight: 44)
                    .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(line) }
            }
            .buttonStyle(RowButtonStyle())
            if hasPhoto {
                Button { Task { await attempt { try await session.setPhoto(nil, of: id) } } } label: {
                    Text("Remove photo").font(.subheadline.weight(.medium)).frame(minHeight: 44).contentShape(.rect)
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func use(_ picked: PhotosPickerItem) async throws {
        defer { self.picked = nil }
        guard let data = try await picked.loadTransferable(type: Data.self) else { throw SquarePhoto.Unreadable() }
        try await session.setPhoto(try await blocking { try SquarePhoto.png(of: data) }, of: id)
    }

    // MARK: Its servers

    private var test: some View {
        Button {
            guard connection != .testing else { return }
            connection = .testing
            Task {
                do {
                    try await session.testConnection(of: id)
                    connection = .works
                    AccessibilityNotification.Announcement(String(localized: "Works")).post()
                } catch {
                    connection = .failed(error.words)
                }
            }
        } label: {
            VStack(alignment: .leading, spacing: 0) {
                CardRow(title: "Test the connection") {
                    switch connection {
                    case .testing: ProgressView()
                    case .works:
                        HStack(spacing: 6) {
                            Icon(.check, size: 16)
                            Text("Works")
                        }
                        .foregroundStyle(Color.ok)
                    case .failed, nil: EmptyView()
                    }
                }
                if case .failed(let words) = connection { FailureLine(words: words).padding(.bottom, 12) }
            }
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
    }

    // MARK: Taking it off this phone

    private func remove(_ account: MailAccount) -> some View {
        Button {
            Task { await attempt { removal = try await list.mail.settings { [id] in try $0.accountRemoval(account: id) } } }
        } label: {
            Text("Remove account…").foregroundStyle(Color.failed).frame(minHeight: 56).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .disabled(isRemoving)
        .alert(
            "Remove “\(account.person.name)”?", isPresented: Binding { removal != nil } set: { if !$0 { removal = nil } },
            presenting: removal
        ) { _ in
            Button("Remove account", role: .destructive) {
                isRemoving = true
                Task {
                    await attempt {
                        try await session.remove(id)
                        session.toast = Toast(text: String(localized: "The account was removed."))
                    }
                    isRemoving = false
                    if !list.accounts.contains(where: { $0.id == id }) { dismiss() }
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: { removal in
            Text(removal.words)
        }
    }

    private func attempt(_ work: () async throws -> Void) async {
        do { try await work() } catch { session.toast = Toast(text: error.words) }
    }
}
