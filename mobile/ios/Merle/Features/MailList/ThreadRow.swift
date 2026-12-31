import SwiftUI

struct ThreadRow: View {
    let thread: ThreadSummary?
    /// Whether a day other than today shows in place of the time, where no heading says it.
    var isDated = false
    /// Takes the place of the preview, and shows at any text size.
    var note: String?
    var isSelected = false
    @Environment(\.dynamicTypeSize) private var textSize

    private var unread: Bool { thread?.unread == true }
    private var isCompact: Bool { Theme.shared.looks.density == .compact }
    private var weight: Font.Weight { unread ? .semibold : .regular }

    var body: some View {
        Group {
            if textSize.isAccessibilitySize { large } else if isCompact { compact } else { usual }
        }
        .padding(.horizontal, 20)
        .overlay(alignment: .topLeading) {
            if unread {
                Circle().fill(Color.cta).frame(width: 8, height: 8).padding(EdgeInsets(top: isCompact ? 18 : 32, leading: 4, bottom: 0, trailing: 0))
            }
        }
        .redacted(reason: thread == nil ? .placeholder : [])
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(spoken)
        .accessibilityAddTraits(.isButton)
    }

    private var usual: some View {
        HStack(spacing: 12) {
            if isSelected { Check() } else if let thread { Avatar(thread.person) } else { Circle().fill(Color.field).frame(width: 40, height: 40) }
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    name.lineLimit(1)
                    count
                    Spacer(minLength: 0)
                    star
                    time
                }
                Text("\(subject)  \(Text(preview).foregroundStyle(Color.mute))").font(.subheadline).lineLimit(1)
            }
        }
        .frame(minHeight: 72)
    }

    /// One line without a photo, the sender in a column of its own.
    private var compact: some View {
        HStack(spacing: 8) {
            if isSelected { Icon(.check, size: 18).foregroundStyle(Color.cta) }
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                name.font(.subheadline).lineLimit(1)
                count
            }
            .containerRelativeFrame(.horizontal, alignment: .leading) { width, _ in width * 0.3 }
            Text("\(subject)  \(Text(preview).foregroundStyle(Color.mute))")
                .font(.subheadline)
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
            star
            time
        }
        .frame(minHeight: 44)
    }

    @ViewBuilder private var count: some View {
        if let thread, thread.messages > 1 { Text(thread.messages, format: .number).font(.footnote).foregroundStyle(Color.mute) }
    }

    @ViewBuilder private var star: some View {
        if thread?.starred == true { Icon(.starFill, size: 14).alignmentGuide(.firstTextBaseline) { $0[.bottom] - 2 } }
    }

    /// The largest text has a line for each thing, and no avatar or preview.
    private var large: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 12) {
                if isSelected { Check() }
                name.lineLimit(2)
            }
            if thread == nil || when != nil { time }
            subject.font(.subheadline).lineLimit(isCompact ? 1 : 3)
            if let note { Text(note).font(.subheadline).foregroundStyle(Color.mute) }
        }
        .padding(.vertical, isCompact ? 6 : 12)
        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
    }

    private var name: some View { Text(thread?.person.name ?? "Someone").fontWeight(weight) }
    private var subject: Text { Text(thread?.subject ?? String(localized: "No subject")).fontWeight(weight) }
    private var preview: String {
        if let note { return note }
        guard let thread else { return "The start of the message" }
        return thread.encrypted ? String(localized: "Encrypted message") : thread.snippet
    }

    private var when: String? {
        guard let date = thread?.date else { return nil }
        return isDated && !Calendar.current.isDateInToday(date) ? date.shortDay : date.formatted(date: .omitted, time: .shortened)
    }

    private var time: some View {
        Text(when ?? "")
            .font(.footnote.monospacedDigit())
            .foregroundStyle(unread ? Color.ink : Color.mute)
            .fixedSize()
    }

    private var spoken: String {
        guard let thread else { return String(localized: "Loading") }
        return [
            unread ? String(localized: "Unread") : nil,
            thread.person.name,
            thread.subject ?? String(localized: "No subject"),
            preview,
            when,
            thread.messages > 1 ? String(localized: "\(thread.messages) messages") : nil,
            thread.starred ? String(localized: "Starred") : nil,
        ].compactMap(\.self).filter { !$0.isEmpty }.joined(separator: ", ")
    }
}

/// In place of the avatar of a selected row.
private struct Check: View {
    @ScaledMetric private var size = 40.0

    var body: some View {
        Icon(.check, size: 20).foregroundStyle(Color.ctaInk).frame(width: size, height: size).background(Color.cta, in: .circle)
    }
}
