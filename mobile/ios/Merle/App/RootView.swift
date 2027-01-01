import SwiftUI

/// Signing in, or the mail once an account is there.
struct RootView: View {
    let session: Session

    var body: some View {
        Group {
            switch session.phase {
            case .opening: Color.frame.ignoresSafeArea()
            case .failed(let reason): FailedView(title: "Merle can't open your mail", reason: reason)
            case .signedOut(let signIn): SignInView(signIn: signIn, session: session)
            case .signedIn(let list): MailView(list: list, session: session)
            }
        }
        .tint(.cta)
        .preferredColorScheme(Theme.shared.scheme)
    }
}
