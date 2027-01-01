import SwiftUI

/// A sheet with a title and a way to close it, half the screen high until it is pulled up unless `detents` say
/// otherwise. The system gives it its glass, so nothing in it paints a background behind everything.
struct BottomSheet<Content: View>: View {
    let title: LocalizedStringKey
    var detents: Set<PresentationDetent> = [.medium, .large]
    /// What was chosen in it is under way: it stays until that is known to have worked.
    var isBusy = false
    @ViewBuilder let content: Content
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) { content }
                    .padding(EdgeInsets(top: 8, leading: 24, bottom: 24, trailing: 24))
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .scrollBounceBehavior(.basedOnSize)
            .scrollDismissesKeyboard(.interactively)
            .navigationTitle(title)
            .toolbarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(role: .close) { dismiss() }.disabled(isBusy) }
            }
        }
        .foregroundStyle(Color.ink)
        .presentationDetents(detents)
        .interactiveDismissDisabled(isBusy)
    }
}
