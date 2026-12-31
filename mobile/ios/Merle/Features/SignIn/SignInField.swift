import SwiftUI

/// A field with its name above it and what is wrong with it below. A secret one can be shown while it is typed.
struct SignInField: View {
    let label: LocalizedStringKey
    var showsLabel = true
    var prompt = ""
    var capitals = TextInputAutocapitalization.never
    var startsFocused = false
    @Binding var text: String
    var failure: String?
    var isSecret = false
    @State private var isShown = false
    @FocusState private var isFocused: Bool
    @Namespace private var pair

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if showsLabel {
                Text(label).font(.subheadline.weight(.medium)).accessibilityLabeledPair(role: .label, id: "field", in: pair)
            }
            HStack(spacing: 0) {
                Group {
                    if isSecret, !isShown {
                        SecureField(label, text: $text, prompt: placeholder)
                    } else {
                        TextField(label, text: $text, prompt: placeholder)
                    }
                }
                .focused($isFocused)
                .textInputAutocapitalization(capitals)
                .autocorrectionDisabled()
                .frame(minHeight: 48)
                .accessibilityLabel(Text(label))
                .accessibilityLabeledPair(role: .content, id: "field", in: pair)
                .accessibilityHint(failure ?? "")
                if isSecret {
                    Button(isShown ? "Hide password" : "Show password", image: isShown ? .eyeOff : .eye) {
                        isShown.toggle()
                        isFocused = true
                    }
                    .labelStyle(.iconOnly)
                    .foregroundStyle(Color.mute)
                    .frame(width: 44, height: 44)
                    .contentShape(.rect)
                }
            }
            .padding(.leading, 14)
            .padding(.trailing, isSecret ? 4 : 14)
            .background(Color.field, in: .rect(cornerRadius: 12))
            .overlay {
                RoundedRectangle(cornerRadius: 12)
                    .strokeBorder(failure != nil ? Color.failed : isFocused ? .cta : .clear, lineWidth: 2)
            }
            .contentShape(.rect)
            .onTapGesture { isFocused = true }
            if let failure { FailureLine(words: failure) }
        }
        .onAppear { if startsFocused { isFocused = true } }
    }

    private var placeholder: Text { Text(prompt).foregroundStyle(Color.mute) }
}
