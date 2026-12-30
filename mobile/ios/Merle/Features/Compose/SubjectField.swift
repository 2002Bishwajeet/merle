import SwiftUI

/// What the message is about.
struct SubjectField: View {
    @Bindable var composer: Composer
    @FocusState.Binding var focus: Composer.Field?
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        let line =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 12))
        line {
            Text("Subject").foregroundStyle(Color.mute).accessibilityHidden(true)
            TextField("Subject", text: $composer.subject, prompt: Text(verbatim: ""))
                .focused($focus, equals: .subject)
                .submitLabel(.next)
                .onSubmit { focus = .body }
                .frame(minHeight: 52)
                .accessibilityLabel("Subject")
        }
        .padding(.vertical, textSize.isAccessibilitySize ? 8 : 0)
    }
}
