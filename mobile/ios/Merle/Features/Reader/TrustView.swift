import SwiftUI

/// The line that says how an email is protected, which opens the details, and Review key where it is needed.
struct TrustView: View {
    let protection: Protection
    let show: (ProtectionView.Page) -> Void

    var body: some View {
        Button { show(.protection) } label: {
            HStack(spacing: 0) {
                protection.tone.icon.frame(width: 40)
                // A line never starts with the dot between two things.
                Text(protection.line.replacing(" ·", with: "\u{A0}·"))
                    .font(.subheadline.weight(protection.tone == .failed ? .medium : .regular))
                    .multilineTextAlignment(.leading)
                    .padding(.leading, 12)
                if !protection.reviewKey { Icon(.chevronRight, size: 16).padding(.leading, 4) }
                Spacer(minLength: 0)
            }
            .foregroundStyle(protection.tone.color)
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityHint("Shows how this email is protected")
        .padding(.top, 4)
        if protection.reviewKey {
            Button("Review key") { show(.key) }
                .buttonStyle(.bordered)
                .buttonBorderShape(.capsule)
                .frame(minHeight: 44)
                .padding(EdgeInsets(top: 0, leading: 52, bottom: 4, trailing: 0))
        }
    }
}
