import SwiftUI

struct AppPasswordField: View {
    @Binding var text: String
    let failure: String?

    var body: some View {
        SignInField(label: "App password", text: $text, failure: failure, isSecret: true)
            .textContentType(.password)
    }
}
