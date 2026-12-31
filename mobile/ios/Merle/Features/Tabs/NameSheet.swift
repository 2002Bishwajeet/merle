import SwiftUI

/// Asks for a tab's name. It stays open, and says why, when that is refused.
struct NameSheet: View {
    let title: LocalizedStringKey
    let action: LocalizedStringKey
    @State var name = ""
    let save: (String) async throws -> Void
    @State private var refusal: String?
    @State private var isSaving = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        BottomSheet(title: title, isBusy: isSaving) {
            SignInField(label: "Name", capitals: .sentences, startsFocused: true, text: $name, failure: refusal)
                .submitLabel(.done)
                .onSubmit(finish)
            MainButton(action, action: finish).padding(.top, 16)
        }
    }

    private func finish() {
        guard !isSaving else { return }
        isSaving = true
        refusal = nil
        Task {
            do {
                try await save(name)
                dismiss()
            } catch {
                refusal = error.words
            }
            isSaving = false
        }
    }
}
