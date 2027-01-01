import SwiftUI

struct AddressView: View {
    @Bindable var signIn: SignIn
    @FocusState private var isFocused: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        SignInCard(
            picture: .address,
            pictureHeight: isFocused ? 112 : 208,
            title: "What's your email address?",
            line: String(localized: "Merle looks up your provider's settings, so you won't need server names."),
            step: 1
        ) {
            SignInField(
                label: "Email address",
                showsLabel: false,
                prompt: "you@example.org",
                text: $signIn.typed,
                failure: signIn.words(for: .email)
            )
            .textContentType(.emailAddress)
            .keyboardType(.emailAddress)
            .submitLabel(.continue)
            .focused($isFocused)
            .onSubmit(lookUp)
            .padding(.top, 20)
            if let failure = signIn.words(for: nil) { FailureLine(words: failure).padding(.top, 8) }
            MainButton("Continue", busy: signIn.isBusy ? "Looking up your provider" : nil, action: lookUp).padding(.top, 16)
            Text("You sign in with an app password, which you make at your provider.")
                .font(.subheadline)
                .foregroundStyle(Color.mute)
                .padding(.top, 16)
        }
        .animation(reduceMotion ? nil : .snappy, value: isFocused)
        .onAppear { isFocused = true }
    }

    private func lookUp() { Task { await signIn.lookUp() } }
}
