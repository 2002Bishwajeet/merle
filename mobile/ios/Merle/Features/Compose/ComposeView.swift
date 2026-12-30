import SwiftUI

/// Writing a message: who it goes to, what it says and what goes with it, on one white sheet.
struct ComposeView: View {
    @State var composer: Composer
    let ended: (Composer.Ending) -> Void
    @FocusState private var focus: Composer.Field?
    @State private var showsCopies = false
    /// An answer shows who it goes to on one line until that is tapped.
    @State private var isShort = false
    @State private var isFormatting = false
    @State private var asksToDiscard = false
    @State private var height: CGFloat = 0
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dismiss) private var dismiss

    init(composer: Composer, ended: @escaping (Composer.Ending) -> Void) {
        _composer = State(initialValue: composer)
        let draft = composer.draft
        let isReply = draft.answers.map { $0.kind != .forward } ?? false
        _isShort = State(initialValue: isReply && !draft.fields.to.isEmpty)
        _showsCopies = State(initialValue: !(draft.fields.cc + draft.fields.bcc).isEmpty)
        self.ended = ended
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                sheet
                    .padding(EdgeInsets(top: 4, leading: 16, bottom: 16, trailing: 16))
                    .frame(maxWidth: .infinity, minHeight: height, alignment: .topLeading)
                    .background {
                        Color.sheet.clipShape(.rect(cornerRadius: 16)).onTapGesture { focus = .body }
                    }
                    .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(Color.line).allowsHitTesting(false) }
                    .padding(.horizontal, 8)
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = max(0, $0 - 8) }
            .foregroundStyle(Color.ink)
            .background(Color.frame)
            .toolbarTitleDisplayMode(.inline)
            .toolbar {
                ComposeToolbar(saved: composer.state.saved, close: { Task { await composer.close() } }, send: send)
            }
            .safeAreaBar(edge: .bottom) { bar }
        }
        .tint(.cta)
        .task { focus = focus ?? firstField }
        .onChange(of: scenePhase) { if scenePhase != .active { Task { await composer.keep() } } }
        .onChange(of: composer.ending) { _, ending in
            guard let ending else { return }
            ended(ending)
            dismiss()
        }
        .alert(composer.problem ?? "", isPresented: Binding { composer.problem != nil } set: { if !$0 { composer.problem = nil } }) {}
        .confirmationDialog("Send it like this?", isPresented: $composer.asks, titleVisibility: .visible) {
            Button("Send anyway") { Task { await composer.send(asItIs: true) } }
        } message: {
            Text(composer.state.questions.map(\.words).joined(separator: " "))
        }
        .confirmationDialog("Delete this draft?", isPresented: $asksToDiscard, titleVisibility: .visible) {
            Button("Delete draft", role: .destructive) { Task { await composer.discard() } }
        }
    }

    private var sheet: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let failure = composer.failure {
                Text(failure).font(.subheadline).foregroundStyle(Color.failed).padding(.vertical, 12)
            }
            if isShort {
                ShortRecipients(people: composer.people) { withAnimation(.snappy(duration: 0.25)) { isShort = false } }
            } else {
                HStack(alignment: .firstTextBaseline) {
                    AddressField(title: "To", field: .to, composer: composer, focus: $focus)
                    if !showsCopies, focus == .to {
                        Button {
                            showsCopies = true
                            focus = .cc
                        } label: {
                            Text("Cc, Bcc").font(.subheadline).foregroundStyle(Color.mute).frame(minHeight: 44).contentShape(.rect)
                        }
                        .buttonStyle(.plain)
                    }
                }
                if !(looksUp && focus == .to), showsCopies {
                    line
                    AddressField(title: "Cc", field: .cc, composer: composer, focus: $focus)
                    if !(looksUp && focus == .cc) {
                        line
                        AddressField(title: "Bcc", field: .bcc, composer: composer, focus: $focus)
                    }
                }
            }
            line
            if looksUp, let field = focus { suggestions(for: field) } else { letter }
        }
    }

    private var looksUp: Bool { !composer.suggestions.isEmpty && [.to, .cc, .bcc].contains(focus) }

    private func suggestions(for field: Composer.Field) -> some View {
        VStack(spacing: 0) {
            ForEach(composer.suggestions, id: \.person.email) { suggestion in
                SuggestionRow(
                    suggestion: suggestion, typed: composer.typed[field] ?? "", isFirst: suggestion == composer.suggestions.first
                ) { composer.add(suggestion.person, to: field) }
            }
        }
        .padding(EdgeInsets(top: 8, leading: -8, bottom: 0, trailing: -8))
    }

    @ViewBuilder private var letter: some View {
        if !isShort {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text("Subject").foregroundStyle(Color.mute).accessibilityHidden(true)
                TextField("Subject", text: $composer.subject, prompt: Text(verbatim: ""))
                    .focused($focus, equals: .subject)
                    .submitLabel(.next)
                    .onSubmit { focus = .body }
                    .frame(minHeight: 52)
                    .accessibilityLabel("Subject")
            }
            line
        }
        DraftNotes(notes: composer.state.notes)
        TextEditor(text: $composer.body, selection: $composer.selection)
            .attributedTextFormattingDefinition(LetterFormatting())
            .font(.body)
            .focused($focus, equals: .body)
            .scrollDisabled(true)
            .scrollContentBackground(.hidden)
            .fixedSize(horizontal: false, vertical: true)
            // The text begins where the fields above do: the system keeps five points at its side.
            .padding(.horizontal, -5)
            .padding(.top, 4)
            .accessibilityLabel("Message")
            // ponytail: TextEditor takes a change of ours a frame later, so a letter typed within that frame ends up
            // before the marker. A UITextView of our own could put both in at once.
            .onChange(of: composer.body) { old, _ in composer.continueList(from: old) }
        ForEach(composer.files, id: \.id) { file in
            DraftFileRow(file: file) { Task { await composer.detach(file) } }.padding(.top, 12)
        }
        if !composer.draft.signature.isEmpty {
            Text(composer.draft.signature).font(.subheadline).foregroundStyle(Color.mute).padding(.top, 20)
        }
        if let answered = composer.draft.answers { AnsweredView(answered: answered).padding(.top, 12) }
    }

    private var line: some View { Color.line.frame(height: 1) }

    private var bar: some View {
        Group {
            if isFormatting {
                FormattingBar(composer: composer) { isFormatting = false }
            } else {
                ToolsBar(composer: composer) {
                    isFormatting = true
                    focus = .body
                } discard: {
                    if composer.isBlank { Task { await composer.discard() } } else { asksToDiscard = true }
                }
            }
        }
        // As the system's bars do: beyond this, holding a tool shows it large.
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .padding(.horizontal, 8)
        .frame(minHeight: 52)
        .glassEffect(.regular.interactive(), in: .capsule)
        .padding(EdgeInsets(top: 0, leading: 16, bottom: 8, trailing: 16))
        .animation(.snappy(duration: 0.2), value: isFormatting)
    }

    private var firstField: Composer.Field {
        let fields = composer.draft.fields
        return fields.to.isEmpty ? .to : fields.subject.isEmpty ? .subject : .body
    }

    private func send() { Task { await composer.send() } }
}

private extension SendQuestion {
    var words: String {
        switch self {
        case .noSubject: String(localized: "It has no subject.")
        case .forgottenAttachment: String(localized: "It mentions an attachment, and no file is attached.")
        }
    }
}
