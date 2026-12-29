import SwiftUI

struct InboxView: View {
    let inbox: Inbox

    var body: some View {
        NavigationStack {
            content
                .navigationTitle("Inbox")
                .toolbarTitleDisplayMode(.inlineLarge)
        }
    }

    @ViewBuilder private var content: some View {
        switch inbox.phase {
        case .opening:
            Color(.systemBackground)
        case .failed(let reason):
            ContentUnavailableView("Merle can't open your mail", systemImage: "exclamationmark.triangle", description: Text(reason))
        case .ready where inbox.ids.isEmpty:
            ContentUnavailableView("No mail waiting", systemImage: "tray")
        case .ready:
            List(inbox.ids.indices, id: \.self) { index in
                ThreadRow(thread: inbox.row(at: index))
                    .task(id: index) { await inbox.show(index) }
            }
            .listStyle(.plain)
        }
    }
}

struct ThreadRow: View {
    let thread: ThreadSummary?
    @Environment(\.dynamicTypeSize) private var textSize

    /// At the largest text sizes the date goes under the sender, which then has the whole line.
    private var heading: AnyLayout {
        textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 8))
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Circle()
                .fill(thread?.unread == true ? Color.accent : .clear)
                .frame(width: 8, height: 8)
            VStack(alignment: .leading, spacing: 2) {
                heading {
                    Text(thread?.sender ?? "Someone")
                        .font(.body.weight(thread?.unread == true ? .semibold : .regular))
                        .lineLimit(textSize.isAccessibilitySize ? 2 : 1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let date = thread?.date {
                        Text(date, format: Calendar.current.isDateInToday(date) ? .dateTime.hour().minute() : .dateTime.day().month())
                            .font(.footnote)
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                }
                Text(thread?.subject ?? "No subject")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
        }
        .padding(.vertical, 4)
        .redacted(reason: thread == nil ? .placeholder : [])
        .accessibilityElement(children: .combine)
        .accessibilityValue(thread?.unread == true ? "Unread" : "")
    }
}

extension Color {
    /// Aegean, Merle's only accent (docs/brand/BRAND.md).
    static let accent = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0x9C / 255, green: 0xC3 / 255, blue: 0xEE / 255, alpha: 1)
            : UIColor(red: 0x1F / 255, green: 0x5F / 255, blue: 0xA6 / 255, alpha: 1)
    })
}
