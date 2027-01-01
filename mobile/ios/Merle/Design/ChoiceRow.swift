import SwiftUI

/// A row that opens a menu to choose from.
struct ChoiceRow<Choice: Hashable>: View {
    var icon: ImageResource?
    let title: LocalizedStringKey
    var note: LocalizedStringKey?
    let choices: [Choice]
    let name: (Choice) -> String
    @Binding var choice: Choice

    var body: some View {
        Menu {
            Picker(title, selection: $choice) { ForEach(choices, id: \.self) { Text(name($0)) } }.labelsHidden()
        } label: {
            CardRow(icon: icon, title: title, note: note, value: name(choice), mark: .chevronDown)
        }
        .buttonStyle(.plain)
    }
}
