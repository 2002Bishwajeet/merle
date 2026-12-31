import SwiftUI

/// The rules of one kind, and another being typed.
struct RuleField: View {
    let title: LocalizedStringKey
    let field: TabEditor.Field
    let editor: TabEditor
    @FocusState private var isFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(.subheadline.weight(.medium)).accessibilityAddTraits(.isHeader)
            FlowLayout {
                ForEach((editor.settings?.rules ?? []).filter { $0.field == field }, id: \.self) { rule in
                    RuleChip(rule: rule) { Task { await editor.remove(rule) } }
                }
                TextField(title, text: words, prompt: Text("Add").foregroundStyle(Color.mute))
                    .focused($isFocused)
                    .keyboardType(field == .subject ? .default : .emailAddress)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.done)
                    .onSubmit(keep)
                    .frame(minHeight: 44)
                    .padding(.horizontal, 8)
                    .accessibilityLabel("Add to \(Text(title))")
                    .accessibilityHint(editor.refusals[field] ?? "")
            }
            .padding(.horizontal, 6)
            .background(Color.field, in: .rect(cornerRadius: 12))
            .overlay {
                RoundedRectangle(cornerRadius: 12)
                    .strokeBorder(editor.refusals[field] != nil ? Color.failed : isFocused ? .cta : .clear, lineWidth: 2)
            }
            .contentShape(.rect)
            .onTapGesture { isFocused = true }
            if let refusal = editor.refusals[field] { FailureLine(words: refusal) }
        }
        .onChange(of: isFocused) { if !isFocused { keep() } }
        // Going back takes the field away with the focus still in it.
        .onDisappear(perform: keep)
    }

    private var words: Binding<String> { Binding { editor.typed[field] ?? "" } set: { editor.typed[field] = $0 } }

    private func keep() { Task { await editor.add(to: field) } }
}
