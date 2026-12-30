import SwiftUI

struct AppPasswordField: View {
    @Binding var text: String
    let failure: String?
    let submit: () -> Void

    var body: some View {
        SignInField(label: "App password", text: $text, failure: failure, isSecret: true)
            .textContentType(.password)
            .submitLabel(.go)
            .onSubmit(submit)
    }
}
