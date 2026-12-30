import SwiftUI

/// Below what was found, or in its place: how far the servers are, and what else can be tried.
struct FoundFooter: View {
    let found: Found
    let search: Search

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if found.isSearching {
                HStack(spacing: 12) {
                    ProgressView()
                    Text("Searching the server…")
                }
            } else {
                if found.ids.isEmpty {
                    Text(found.nothing).font(.title2.weight(.semibold)).foregroundStyle(Color.ink).accessibilityAddTraits(.isHeader)
                }
                ForEach(found.outcome, id: \.self) { Text($0) }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) { buttons }
                    VStack(alignment: .leading, spacing: 8) { buttons }
                }
                .padding(.top, 4)
            }
        }
        .font(.subheadline)
        .foregroundStyle(Color.mute)
        .padding(EdgeInsets(top: found.ids.isEmpty ? 40 : 20, leading: 24, bottom: 20, trailing: 24))
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var buttons: some View {
        if !found.refusals.isEmpty { button("Search on server", icon: .search, action: found.askAgain) }
        if found.ids.isEmpty {
            if found.folder != nil { button("Search every folder") { search.scope = .everywhere } }
            button("Clear") { search.text = "" }
        }
    }

    private func button(_ title: LocalizedStringKey, icon: ImageResource? = nil, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if let icon { Icon(icon, size: 18) }
                Text(title).fontWeight(.medium)
            }
            .foregroundStyle(Color.ink)
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .frame(minHeight: 44)
        }
        .buttonStyle(RowButtonStyle(background: .raised))
        .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(Color.line).allowsHitTesting(false) }
    }
}
