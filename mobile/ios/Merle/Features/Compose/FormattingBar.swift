import SwiftUI

/// Bold, italic, a list or a link for the chosen text, or for what is typed next.
struct FormattingBar: View {
    let composer: Composer
    let close: () -> Void
    @State private var asksAddress = false
    @State private var address = ""

    var body: some View {
        let looks = composer.looks
        HStack(spacing: 0) {
            BarButton(title: "Bold", icon: .bold, isOn: looks.bold, action: { composer.toggle(\.bold) })
            Spacer(minLength: 0)
            BarButton(title: "Italic", icon: .italic, isOn: looks.italic, action: { composer.toggle(\.italic) })
            Spacer(minLength: 0)
            BarButton(title: "Bulleted list", icon: .list, isOn: looks.list, action: composer.toggleList)
            Spacer(minLength: 0)
            BarButton(title: "Link", icon: .link, isOn: looks.link != nil) {
                address = looks.link?.absoluteString ?? ""
                asksAddress = true
            }
            Spacer(minLength: 0)
            BarButton(title: "Close formatting", icon: .close, action: close)
        }
        .disabled(composer.isSending)
        .alert("Link", isPresented: $asksAddress) {
            TextField("Address", text: $address)
                .keyboardType(.URL)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            Button("Add") {
                if let whole = linkAddress(typed: address) {
                    composer.link(to: whole, words: address)
                } else {
                    composer.problem = String(localized: "\(address) isn't a web or email address.")
                }
            }
            if looks.link != nil { Button("Remove link", role: .destructive, action: composer.unlink) }
            Button("Cancel", role: .cancel) {}
        }
    }
}
