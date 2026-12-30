import SwiftUI

/// What went wrong, read out as it appears.
struct FailureLine: View {
    let words: String

    var body: some View {
        Text(words)
            .font(.subheadline)
            .foregroundStyle(Color.failed)
            .onChange(of: words, initial: true) { AccessibilityNotification.Announcement(words).post() }
    }
}
