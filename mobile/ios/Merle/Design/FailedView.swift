import SwiftUI

/// What went wrong, where a screen would have been.
struct FailedView: View {
    let title: LocalizedStringKey
    let reason: String

    var body: some View {
        ContentUnavailableView(title, image: "triangle-alert", description: Text(reason))
            .foregroundStyle(Color.ink)
            .background(Color.frame)
    }
}
