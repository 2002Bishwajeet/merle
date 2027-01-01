import SwiftUI

/// Writing a message: who it goes to, what it says and what goes with it, on one white sheet.
struct ComposeView: View {
    @Bindable var composer: Composer
    let session: Session
    @FocusState private var focus: Composer.Field?
    @State private var showsCopies: Bool
    /// An answer shows who it goes to on one line until that is tapped.
    @State private var isShort: Bool
    @State private var isFormatting = false
    @State private var asksToDiscard = false
    @State private var showsKeys = false
    @State private var picksTime = false
    /// The time picked, until its sheet is gone.
    @State private var picked: Date?
    @State private var height: CGFloat = 0
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(composer: Composer, session: Session) {
        self.composer = composer
        self.session = session
        let draft = composer.draft
        let isReply = draft.answers.map { $0.kind != .forward } ?? false
        _isShort = State(initialValue: isReply && !draft.fields.to.isEmpty)
        _showsCopies = State(initialValue: !(draft.fields.cc + draft.fields.bcc).isEmpty)
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                sheet
                    .disabled(composer.isSending)
                    .padding(EdgeInsets(top: 4, leading: 16, bottom: 16, trailing: 16))
                    .frame(maxWidth: .infinity, minHeight: height, alignment: .topLeading)
                    .background {
                        Color.sheet.clipShape(.rect(cornerRadius: 16)).onTapGesture { focus = .body }
                    }
                    .outlined(16)
                    .padding(.horizontal, 8)
            }
            .scrollDismissesKeyboard(.interactively)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height = max(0, $0 - 8) }
            .foregroundStyle(Color.ink)
            .background(Color.frame)
            .toolbarTitleDisplayMode(.inline)
            .toolbar { ComposeToolbar(composer: composer) { send() } sendLater: { send(at: $0) } pickDate: { picksTime = true } }
            .safeAreaBar(edge: .bottom) { bar }
        }
        .tint(.cta)
        .offeringTimes()
        .onAppear { composer.isShown = true }
        .task { focus = focus ?? firstField }
        .onChange(of: scenePhase) { if scenePhase != .active { Task { await composer.keep() } } }
        .telling(composer, unless: isCovered)
        .confirmationDialog("Send it like this?", isPresented: asks, titleVisibility: .visible) {
            Button("Send anyway") { send(at: composer.time, asItIs: true) }
        } message: {
            Text(composer.question ?? "")
        }
        .sheet(isPresented: $showsKeys) { EncryptionView(composer: composer).telling(composer) }
        // Only then can what stops it be told.
        .sheet(isPresented: $picksTime, onDismiss: sendPicked) {
            TimeSheet.sendLater(picksDate: true) { picked = $0 }.telling(composer)
        }
        .confirmationDialog("Delete this draft?", isPresented: $asksToDiscard, titleVisibility: .visible) {
            Button("Delete draft", role: .destructive) { Task { await composer.discard() } }
        }
    }

    private var isCovered: Bool { showsKeys || picksTime }

    /// Asked once no sheet covers it.
    private var asks: Binding<Bool> { Binding { composer.question != nil && !isCovered } set: { if !$0 { composer.question = nil } } }

    private func sendPicked() {
        guard let time = picked else { return }
        picked = nil
        send(at: time)
    }

    private func send(at time: Date? = nil, asItIs: Bool = false) {
        // At once: what the screen says of the message now is what counts.
        Task.immediate { await session.send(composer, at: time, asItIs: asItIs) }
    }

    private var sheet: some View {
        VStack(alignment: .leading, spacing: 0) {
            if composer.isTakenBack {
                Text("It won't be sent until you send or schedule it again.").font(.subheadline).foregroundStyle(Color.mute).padding(.vertical, 12)
            }
            ForEach([composer.refusal, composer.failure].compactMap(\.self), id: \.self) { words in
                FailureLine(words: words).padding(.vertical, 12)
            }
            if isShort {
                ShortRecipients(people: composer.people) { withAnimation(reduceMotion ? nil : .snappy(duration: 0.25)) { isShort = false } }
            } else {
                ForEach(fields, id: \.self) { field in
                    if field != .to { Rule() }
                    HStack(alignment: .firstTextBaseline) {
                        AddressField(field: field, composer: composer, focus: $focus)
                        if !textSize.isAccessibilitySize { copies }
                    }
                    if textSize.isAccessibilitySize { copies }
                }
            }
            Rule()
            if looksUp, let field = focus { suggestions(for: field) } else { letter }
        }
    }

    private var looksUp: Bool { !composer.suggestions.isEmpty && Composer.Field.recipients.contains { $0 == focus } }

    /// The address fields down to the one that looks someone up, whose suggestions come right below it.
    private var fields: ArraySlice<Composer.Field> {
        let shown = showsCopies ? Composer.Field.recipients : [.to]
        guard looksUp, let place = shown.firstIndex(where: { $0 == focus }) else { return shown[...] }
        return shown[...place]
    }

    @ViewBuilder private var copies: some View {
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
            SubjectField(composer: composer, focus: $focus)
            Rule()
        }
        DraftNotes(composer: composer)
        LetterField(composer: composer, focus: $focus)
        ForEach(composer.state.files, id: \.id) { file in
            DraftFileRow(file: file) { Task { await composer.detach(file) } }.padding(.top, 12)
        }
        if composer.attaching > 0 { AttachingRow(count: composer.attaching).padding(.top, 12) }
        if !composer.draft.signature.isEmpty {
            Text(composer.draft.signature).font(.subheadline).foregroundStyle(Color.mute).padding(.top, 20)
        }
        if let answered = composer.draft.answers { AnsweredView(answered: answered).padding(.top, 12) }
    }

    private var bar: some View {
        Group {
            if isFormatting {
                FormattingBar(composer: composer) { isFormatting = false }
            } else {
                ToolsBar(composer: composer) {
                    isFormatting = true
                    focus = .body
                } showKeys: {
                    showsKeys = true
                } discard: {
                    Task { if await composer.isBlank() { await composer.discard() } else { asksToDiscard = true } }
                }
            }
        }
        // As the system's bars do: beyond this, holding a tool shows it large.
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .padding(.horizontal, 8)
        .frame(minHeight: 52)
        .glassEffect(.regular.interactive(), in: .capsule)
        .padding(EdgeInsets(top: 0, leading: 16, bottom: 8, trailing: 16))
        .animation(reduceMotion ? nil : .snappy(duration: 0.2), value: isFormatting)
    }

    private var firstField: Composer.Field {
        let fields = composer.draft.fields
        return fields.to.isEmpty ? .to : fields.subject.isEmpty ? .subject : .body
    }
}

private extension View {
    /// Tells why what was asked of `composer` didn't happen, `unless` a sheet covers this: it tells it itself then.
    func telling(_ composer: Composer, unless isCovered: Bool = false) -> some View {
        alert(composer.problem ?? "", isPresented: Binding { !isCovered && composer.problem != nil } set: { if !$0 { composer.problem = nil } }) {}
    }
}
