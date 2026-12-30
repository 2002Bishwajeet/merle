import SwiftUI

/// Says that an email's images aren't loaded, with a way to load them where there is one.
struct ImagesNotice: View {
    let message: OpenedMessage
    let reader: Reader
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        switch message.images {
        case .blocked:
            let isLarge = textSize.isAccessibilitySize
            let line = isLarge ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 16))
            line {
                Text("Images blocked").foregroundStyle(Color.mute).frame(maxWidth: .infinity, alignment: .leading)
                Group {
                    Button { Task { await reader.loadImages(of: message) } } label: { action("Load") }
                        .accessibilityLabel("Load images")
                    Button { Task { await reader.alwaysLoadImages(of: message) } } label: { action("Always for this sender") }
                        .accessibilityLabel("Always load images from this sender")
                }
                .buttonStyle(.borderless)
                .layoutPriority(1)
            }
            .font(.subheadline)
            .padding(.top, 8)
        case .neverInEncrypted:
            note("Images stay blocked in encrypted mail.")
        case .neverInJunk:
            note("Images never load in junk mail.")
        case .none, .loaded:
            EmptyView()
        }
    }

    private func action(_ label: LocalizedStringKey) -> some View {
        Text(label).fontWeight(.semibold).frame(minHeight: 44).contentShape(.rect)
    }

    private func note(_ text: LocalizedStringKey) -> some View {
        Text(text).font(.subheadline).foregroundStyle(Color.mute).padding(.top, 12)
    }
}
