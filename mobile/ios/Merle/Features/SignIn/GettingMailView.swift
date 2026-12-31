import SwiftUI

/// The first sync, which goes on behind the inbox.
struct GettingMailView: View {
    let link: Session.Link
    let openInbox: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        SignInCard(
            picture: .gettingMail,
            pictureHeight: 232,
            title: link == .inStep ? "Your mail is here" : "Getting your mail",
            step: 3
        ) {
            switch link {
            case .connecting: ProgressView(value: 0).padding(.top, 20)
            case .gettingMail(let stored, let total):
                ProgressView(value: Double(stored), total: Double(total)).padding(.top, 20)
                Text("\(stored.formatted()) of \(total.formatted())").font(.subheadline).monospacedDigit().padding(.top, 12)
            case .inStep: EmptyView()
            case .waiting(let reason), .refused(let reason), .noPassword(let reason), .ended(let reason):
                FailureLine(words: reason).padding(.top, 12)
            }
            if link != .inStep {
                Text("You can start reading. The rest comes in while Merle is open.")
                    .font(.subheadline)
                    .foregroundStyle(Color.mute)
                    .padding(.top, 4)
            }
            MainButton("Open inbox", action: openInbox).padding(.top, 24)
        }
        .animation(reduceMotion ? nil : .snappy, value: link)
        .navigationBarBackButtonHidden()
    }
}
