import SwiftUI

/// The text of the message, as long as it gets: the sheet scrolls, not the field.
struct LetterField: View {
    @Bindable var composer: Composer
    @FocusState.Binding var focus: Composer.Field?

    var body: some View {
        TextEditor(text: $composer.body, selection: $composer.selection)
            .attributedTextFormattingDefinition(LetterFormatting(link: .cta))
            .font(.body)
            .focused($focus, equals: .body)
            .scrollDisabled(true)
            .scrollContentBackground(.hidden)
            .fixedSize(horizontal: false, vertical: true)
            .onReceive(NotificationCenter.default.publisher(for: UITextView.textDidBeginEditingNotification)) { Typing.began(in: $0.object as? UIView) }
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { _ in Typing.showCursor() }
            // The text begins where the fields above do: the system keeps five points at its side.
            .padding(.horizontal, -5)
            .padding(.top, 4)
            .accessibilityLabel("Message")
            // ponytail: TextEditor takes a change of ours a frame later, so a letter typed within that frame ends up
            // before the marker. A UITextView of our own could put both in at once.
            .onChange(of: composer.body) { old, _ in composer.continueList(from: old) }
            .onChange(of: composer.selection) { composer.endLink() }
    }
}
