import SwiftUI

/// Files on their way into the message, read out as they start.
struct AttachingRow: View {
    let count: Int

    private var words: String {
        count == 1 ? String(localized: "Attaching a file") : String(localized: "Attaching \(count) files")
    }

    var body: some View {
        HStack(spacing: 12) {
            ProgressView().frame(width: 22)
            Text(words).font(.subheadline)
            Spacer(minLength: 0)
        }
        .foregroundStyle(Color.mute)
        .padding(14)
        .background(Color.field, in: .rect(cornerRadius: 12))
        .accessibilityElement(children: .combine)
        .onAppear { AccessibilityNotification.Announcement(words).post() }
    }
}
