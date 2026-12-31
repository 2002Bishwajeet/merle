import SwiftUI

/// One tab: its name, what sends mail to it, and for one of the user's own the way to delete it.
struct TabPage: View {
    let list: MailList
    let showMail: (String) -> Void
    @State private var editor: TabEditor
    @State private var isRenaming = false
    @State private var asksToDelete = false
    @Environment(\.dismiss) private var dismiss

    init(id: String, list: MailList, showMail: @escaping (String) -> Void) {
        self.list = list
        self.showMail = showMail
        _editor = State(initialValue: TabEditor(id, list: list))
    }

    var body: some View {
        ScrollView {
            if let tab = editor.settings {
                VStack(alignment: .leading, spacing: 16) {
                    heading(tab)
                    if tab.own {
                        RuleField(title: "From", field: .from, editor: editor)
                        RuleField(title: "Subject has", field: .subject, editor: editor)
                        RuleField(title: "Mailing list", field: .list, editor: editor)
                    }
                    if !tab.isPrimary { learning(tab) }
                    Color.line.frame(height: 1)
                    mail(tab)
                    if tab.own {
                        Color.line.frame(height: 1)
                        Button { asksToDelete = true } label: {
                            Text("Delete tab…").foregroundStyle(Color.failed).frame(minHeight: 44).contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                        .confirmationDialog("Delete the tab “\(tab.name)”?", isPresented: $asksToDelete, titleVisibility: .visible) {
                            Button("Delete tab", role: .destructive) {
                                dismiss()
                                Task { await editor.delete() }
                            }
                        } message: {
                            Text("Its messages go to the next tab that takes them, or back to Primary.")
                        }
                    }
                }
                .padding(EdgeInsets(top: 20, leading: 16, bottom: 12, trailing: 16))
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.sheet, in: .rect(cornerRadius: 16))
                .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(Color.line) }
                .padding(.horizontal, 8)
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .foregroundStyle(Color.ink)
        .background(Color.frame)
        .navigationTitle(editor.settings?.name ?? "")
        .toolbarTitleDisplayMode(.inline)
        .toolbar(removing: .title)
        .sheet(isPresented: $isRenaming) {
            NameSheet(title: "Rename tab", action: "Rename", name: editor.settings?.name ?? "") { try await editor.rename(to: $0) }
        }
        .task(id: list.reads) { await editor.load() }
    }

    private func heading(_ tab: TabSettings) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(tab.name)
                    .font(.title2.weight(.semibold))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)
                Button("Rename \(tab.name)", image: .squarePen) { isRenaming = true }
                    .labelStyle(.iconOnly)
                    .buttonStyle(.plain)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(.rect)
            }
            Text(tab.own ? String(localized: "A message comes here when any of these is true.") : tab.takes)
                .font(.subheadline)
                .foregroundStyle(Color.mute)
        }
    }

    private func learning(_ tab: TabSettings) -> some View {
        Toggle(isOn: Binding { tab.learns } set: { learns in Task { await editor.learn(learns) } }) {
            VStack(alignment: .leading, spacing: 0) {
                Text("Learn from what I move here")
                Text("Merle sorts the next ones like them. This stays on this iPhone.").font(.subheadline).foregroundStyle(Color.mute)
            }
        }
        .tint(.cta)
    }

    /// How much belongs here, and the way to it.
    private func mail(_ tab: TabSettings) -> some View {
        let count = tab.own ? editor.belonging : tab.conversations
        return Button { showMail(tab.id) } label: {
            HStack(spacing: 12) {
                Text(count.map(TabSettings.belonging) ?? "").frame(maxWidth: .infinity, alignment: .leading)
                if !tab.hidden { Icon(.chevronRight, size: 18).foregroundStyle(Color.mute) }
            }
            .multilineTextAlignment(.leading)
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .disabled(tab.hidden)
        .accessibilityHint("Shows the tab")
        .onChange(of: count) { old, count in
            guard old != nil, let count else { return }
            var words = AttributedString(TabSettings.belonging(count))
            words.accessibilitySpeechAnnouncementPriority = .low
            AccessibilityNotification.Announcement(words).post()
        }
    }
}
