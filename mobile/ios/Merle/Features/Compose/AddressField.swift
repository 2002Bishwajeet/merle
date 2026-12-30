import SwiftUI

/// To, Cc or Bcc: the people in it, and what is being typed.
struct AddressField: View {
    let title: LocalizedStringKey
    let field: Composer.Field
    let composer: Composer
    @FocusState.Binding var focus: Composer.Field?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(title).foregroundStyle(Color.mute).accessibilityHidden(true)
            FlowLayout {
                ForEach(composer.people[field] ?? [], id: \.self) { person in
                    PersonChip(person: person) { composer.remove(person, from: field) }
                }
                TextField(title, text: Binding { composer.typed[field] ?? "" } set: { composer.typed[field] = $0 }, prompt: Text(verbatim: ""))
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
        .frame(minHeight: 52)
        .contentShape(.rect)
        .onTapGesture { focus = field }
        .task(id: composer.typed[field]) { if composer.typed[field] != nil { await composer.look(in: field) } }
        .onChange(of: focus) { old, _ in if old == field { composer.leave(field) } }
    }

    /// Return takes the first suggestion, then what was typed as it is, and on an empty field it goes on.
    private func submit() {
        if let first = composer.suggestions.first {
            composer.add(first.person, to: field)
        } else if composer.typed[field]?.isEmpty == false {
            composer.leave(field)
        } else {
            focus = .subject
            return
        }
        focus = field
    }
}
