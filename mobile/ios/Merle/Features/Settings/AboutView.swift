import SwiftUI

struct AboutView: View {
    let openLicences: () -> Void
    @State private var isCopied = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Color.clear
                    .frame(height: 216)
                    .overlay(alignment: .bottom) { Image(.welcome).resizable().scaledToFill() }
                    .clipped()
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 0) {
                    Image(.wordmark).resizable().scaledToFit().frame(height: 40).accessibilityLabel("Merle").accessibilityAddTraits(.isHeader)
                    Text("Open code. Sealed letters.").padding(.top, 12)
                    Text("Merle is French for blackbird. It is free software under AGPL-3.0-or-later.")
                        .font(.subheadline)
                        .foregroundStyle(Color.mute)
                        .padding(EdgeInsets(top: 8, leading: 0, bottom: 12, trailing: 0))
                    CardRow(title: "Version") { Text(version()) }.accessibilityElement(children: .combine)
                    if let source = URL(string: sourceLink()) {
                        Link(destination: source) { CardRow(title: "Source code", mark: .externalLink) }.buttonStyle(.plain)
                    }
                    Button(action: openLicences) { CardRow(title: "Licences") }.buttonStyle(.plain)
                    Button(action: copy) {
                        CardRow(
                            title: "Copy details for a report", note: "Never an address, a server or a path.",
                            value: isCopied ? String(localized: "Copied") : nil, mark: isCopied ? .check : .copy
                        )
                    }
                    .buttonStyle(.plain)
                    Text("Print: Charles Meryon, *Le Pont-au-Change*, 1854.")
                        .font(.subheadline)
                        .foregroundStyle(Color.mute)
                        .padding(.top, 12)
                }
                .padding(EdgeInsets(top: 20, leading: 20, bottom: 16, trailing: 20))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .clipShape(.rect(cornerRadius: 16))
            .onCard()
            .padding(.bottom, 8)
        }
        .cardPage(String(localized: "About"))
    }

    private func copy() {
        UIPasteboard.general.string = reportDetails(system: "iOS \(UIDevice.current.systemVersion)", model: UIDevice.modelNumber)
        isCopied = true
        AccessibilityNotification.Announcement(String(localized: "Copied")).post()
    }
}
