import SwiftUI

/// Why no new mail comes in, above the list; nothing while it does.
struct SyncNotice: View {
    let link: Session.Link
    let signInAgain: () -> Void

    var body: some View {
        if let reason {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Icon(.triangleAlert, size: 18)
                VStack(alignment: .leading, spacing: 0) {
                    Text(reason).font(.subheadline)
                    if case .refused = link {
                        Button(action: signInAgain) {
                            Text("Sign in again")
                                .font(.subheadline.bold())
                                .foregroundStyle(Color.cta)
                                .frame(minHeight: 44)
                                .contentShape(.rect)
                        }
                        .buttonStyle(.borderless)
                    }
                }
            }
            .foregroundStyle(Color.mute)
            .padding(.horizontal, 24)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    private var reason: String? {
        switch link {
        case .waiting(let reason), .refused(let reason), .ended(let reason): reason
        case .connecting, .gettingMail, .inStep: nil
        }
    }
}

extension Session.Link {
    /// "Getting mail, 3,120 of 5,040".
    var progress: String? {
        guard case .gettingMail(let stored, let total) = self else { return nil }
        return String(localized: "Getting mail, \(stored.formatted()) of \(total.formatted())")
    }
}
