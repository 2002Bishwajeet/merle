import SwiftUI

/// To, Cc or Bcc: the people in it, and what is being typed.
struct AddressField: View {
    let field: Composer.Field
    let composer: Composer
    @FocusState.Binding var focus: Composer.Field?
    @Environment(\.dynamicTypeSize) private var textSize

    private var title: LocalizedStringKey {
        switch field {
        case .cc: "Cc"
        case .bcc: "Bcc"
        default: "To"
        }
    }

    var body: some View {
        let line =
            textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 8))
        line {
            Text(title).foregroundStyle(Color.mute).accessibilityHidden(true)
            FlowLayout {
                ForEach(composer.people[field] ?? [], id: \.self) { person in
                    PersonChip(person: person) { composer.remove(person, from: field) }
                }
                TextField(title, text: words, prompt: Text(verbatim: ""))
                    .focused($focus, equals: field)
                    .keyboardType(.emailAddress)
                    .textContentType(.emailAddress)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.next)
                    .onSubmit(submit)
                    .frame(minHeight: 44)
                    // An empty prompt takes the field's name along.
                    .accessibilityLabel(title)
            }
        }
        .padding(.vertical, textSize.isAccessibilitySize ? 8 : 0)
        .frame(minHeight: 52)
        .contentShape(.rect)
        .onTapGesture { focus = field }
        .task(id: composer.typed[field]) { if composer.typed[field] != nil { await composer.look(in: field) } }
        .onChange(of: focus) { old, _ in if old == field { composer.leave(field) } }
    }

    private var words: Binding<String> { Binding { composer.typed[field] ?? "" } set: { composer.typed[field] = $0 } }

    /// Return stays for the next person, and on an empty field it goes on.
    private func submit() { focus = composer.enter(in: field) ? field : .subject }
}
