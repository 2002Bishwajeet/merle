import SwiftUI

/// A conversation: its letters on one white sheet, and what to do with them on the frame below.
struct ReaderView: View {
    @State var reader: Reader
    let list: MailList
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let failure = reader.failure {
                    Text(failure).font(.subheadline).foregroundStyle(Color.failed).padding(.bottom, 12)
                }
                if let conversation = reader.conversation {
                    subject(conversation)
                    ForEach(reader.parts) { part($0) }
                }
            }
            .padding(EdgeInsets(top: 20, leading: 16, bottom: 32, trailing: 16))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .background(Color.sheet)
        .clipShape(.rect(cornerRadius: 16))
        .overlay { RoundedRectangle(cornerRadius: 16).strokeBorder(Color.line) }
        .padding(.horizontal, 8)
        .safeAreaInset(edge: .top, spacing: 0) { back }
        .safeAreaInset(edge: .bottom, spacing: 0) { bottomBar }
        .foregroundStyle(Color.ink)
        .background(Color.frame)
        .toolbar(.hidden, for: .navigationBar)
        .task {
            await reader.load()
            await list.refresh(reader.thread)
        }
    }

    private var back: some View {
        HStack {
            Button { dismiss() } label: {
                HStack(spacing: 0) {
                    Icon("chevron-left", size: 24)
                    Text(reader.folder.title).fontWeight(.medium)
                }
                .padding(.trailing, 12)
                .frame(minHeight: 48)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Back to \(reader.folder.title)")
            Spacer()
        }
        .padding(.horizontal, 16)
    }

    private func subject(_ conversation: Conversation) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Text(conversation.subject ?? String(localized: "No subject"))
                .font(.title2.weight(.semibold))
                .frame(maxWidth: .infinity, alignment: .leading)
                .textSelection(.enabled)
                .accessibilityAddTraits(.isHeader)
            IconButton(
                icon: conversation.starred ? "star-fill" : "star",
                label: conversation.starred ? "Remove star" : "Star",
                color: conversation.starred ? .ink : .mute
            ) {
                Task {
                    await reader.star()
                    await list.refresh(reader.thread)
                }
            }
            .padding(EdgeInsets(top: -8, leading: 0, bottom: -8, trailing: -11))
        }
        .padding(.bottom, 8)
    }

    @ViewBuilder private func part(_ part: Reader.Part) -> some View {
        switch part {
        case .folded(let message):
            Button {
                Task {
                    await reader.open(message)
                    await list.refresh(reader.thread)
                }
            } label: { FoldedMessage(message: message) }.buttonStyle(.plain)
            Color.line.frame(height: 1)
        case .more(let count):
            Button { reader.showAll() } label: {
                HStack(spacing: 12) {
                    Icon("ellipsis", size: 20).frame(width: 40)
                    Text("\(count) more messages").font(.subheadline)
                    Spacer(minLength: 0)
                }
                .foregroundStyle(Color.mute)
                .frame(minHeight: 48)
                .contentShape(.rect)
            }
            .buttonStyle(.plain)
            Color.line.frame(height: 1)
        case .open(let message):
            MessageView(message: message, reader: reader)
            if message.id != reader.newest?.id { Color.line.frame(height: 1) }
        }
    }

    private var bottomBar: some View {
        HStack(spacing: 4) {
            if reader.folder.canArchive {
                IconButton(icon: "archive", label: "Archive") { leave { await list.archive(reader.thread) } }
            }
            if reader.folder.canTrash {
                IconButton(icon: "trash", label: "Delete") { leave { await list.trash(reader.thread) } }
            }
            Menu {
                Button("Mark as unread") {
                    leave {
                        await reader.markUnread()
                        await list.refresh(reader.thread)
                    }
                }
            } label: {
                Icon("ellipsis").frame(minWidth: 44, minHeight: 44).contentShape(.rect)
            }
            .accessibilityLabel("More")
            Spacer(minLength: 0)
            if (reader.newest?.correspondents ?? 0) > 1 {
                Button("Reply") { list.notBuilt("Reply") }.buttonStyle(OutlineButtonStyle())
                Button("Reply all") { list.notBuilt("Reply all") }.buttonStyle(OutlineButtonStyle()).padding(.leading, 4)
            } else {
                Button { list.notBuilt("Reply") } label: {
                    HStack(spacing: 8) {
                        Icon("reply", size: 20)
                        Text("Reply")
                    }
                }
                .buttonStyle(OutlineButtonStyle())
            }
        }
        .fontWeight(.semibold)
        .lineLimit(1)
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        .padding(EdgeInsets(top: 8, leading: 13, bottom: 8, trailing: 24))
        .background(Color.frame)
    }

    private func leave(_ work: @escaping () async -> Void) {
        dismiss()
        Task { await work() }
    }
}

/// An email of a conversation that isn't open.
private struct FoldedMessage: View {
    let message: MessageSummary

    var body: some View {
        HStack(spacing: 12) {
            Avatar(message.sender)
            VStack(alignment: .leading, spacing: 0) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(message.sender.name).font(.subheadline.weight(.medium))
                    Spacer(minLength: 0)
                    Text(message.date?.shortDay ?? "").font(.footnote).foregroundStyle(Color.mute)
                }
                Text(message.encrypted ? String(localized: "Encrypted message") : message.snippet)
                    .font(.subheadline)
                    .foregroundStyle(Color.mute)
            }
            .lineLimit(1)
        }
        .frame(minHeight: 64)
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
        .accessibilityHint("Opens this message")
    }
}

/// An open email: who it is from, how it is protected, and its text.
private struct MessageView: View {
    let message: OpenedMessage
    let reader: Reader
    @State private var shown: ProtectionView.Page?
    @Environment(\.colorScheme) private var scheme
    @Environment(\.dynamicTypeSize) private var textSize

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            sender.padding(.top, 12)
            if let protection = message.protection { trust(protection) }
            images
            content.padding(.top, 12)
            ForEach(Array(message.attachments.enumerated()), id: \.offset) { _, file in
                HStack(spacing: 12) {
                    Icon("paperclip", size: 20).foregroundStyle(Color.mute)
                    Text(file.name)
                    Spacer(minLength: 0)
                    Text(Int64(file.size), format: .byteCount(style: .file)).foregroundStyle(Color.mute)
                }
                .font(.subheadline)
                .padding(12)
                .background(Color.field, in: .rect(cornerRadius: 12))
                .padding(.top, 16)
                .accessibilityElement(children: .combine)
            }
        }
        .padding(.bottom, 20)
        .sheet(item: $shown) { ProtectionView(message: message, reader: reader, page: $0) }
    }

    private var sender: some View {
        HStack(alignment: .top, spacing: 12) {
            if !textSize.isAccessibilitySize { Avatar(message.sender) }
            VStack(alignment: .leading, spacing: 0) {
                let line = textSize.isAccessibilitySize
                    ? AnyLayout(VStackLayout(alignment: .leading)) : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 8))
                line {
                    Text(message.sender.name).fontWeight(.semibold).frame(maxWidth: .infinity, alignment: .leading)
                    Text(message.date?.inReader ?? "").font(.footnote.monospacedDigit()).foregroundStyle(Color.mute)
                }
                Group {
                    if message.sender.email != message.sender.name { Text(message.sender.email) }
                    if let recipients = message.recipients { Text(recipients) }
                }
                .font(.subheadline)
                .foregroundStyle(Color.mute)
            }
        }
        .accessibilityElement(children: .combine)
    }

    @ViewBuilder private func trust(_ protection: Protection) -> some View {
        Button { shown = .protection } label: {
            HStack(spacing: 0) {
                protection.tone.icon.frame(width: 40)
                // A line never starts with the dot between two things.
                Text(protection.line.replacing(" ·", with: "\u{A0}·"))
                    .font(.subheadline.weight(protection.tone == .failed ? .medium : .regular))
                    .multilineTextAlignment(.leading)
                    .padding(.leading, 12)
                if !protection.reviewKey { Icon("chevron-right", size: 16).padding(.leading, 4) }
                Spacer(minLength: 0)
            }
            .foregroundStyle(protection.tone.color)
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityHint("Shows how this email is protected")
        .padding(.top, 4)
        if protection.reviewKey {
            Button("Review key") { shown = .key }
                .font(.subheadline.weight(.medium))
                .buttonStyle(OutlineButtonStyle(radius: 8, minHeight: 36))
                .padding(.vertical, 4)
                .contentShape(.rect)
                .padding(EdgeInsets(top: 0, leading: 52, bottom: 4, trailing: 0))
        }
    }

    @ViewBuilder private var images: some View {
        switch message.images {
        case .blocked:
            let line = textSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 0))
            line {
                Text("Images blocked").foregroundStyle(Color.mute).frame(maxWidth: .infinity, alignment: .leading)
                Group {
                    Button { Task { await reader.loadImages(of: message) } } label: { imageAction("Load") }
                        .accessibilityLabel("Load images")
                    Button { Task { await reader.alwaysLoadImages(of: message) } } label: { imageAction("Always for this sender") }
                        .accessibilityLabel("Always load images from this sender")
                }
                .buttonStyle(.plain)
                .padding(.leading, textSize.isAccessibilitySize ? -8 : 0)
                .layoutPriority(1)
            }
            .font(.subheadline)
            .padding(EdgeInsets(top: 8, leading: 0, bottom: 0, trailing: -8))
        case .neverInEncrypted:
            note("Images stay blocked in encrypted mail.")
        case .neverInJunk:
            note("Images stay blocked in Junk.")
        case .none, .loaded:
            EmptyView()
        }
    }

    private func imageAction(_ label: LocalizedStringKey) -> some View {
        Text(label).fontWeight(.semibold).padding(.horizontal, 8).frame(minHeight: 44).contentShape(.rect)
    }

    private func note(_ text: LocalizedStringKey) -> some View {
        Text(text).font(.subheadline).foregroundStyle(Color.mute).padding(.top, 12)
    }

    @ViewBuilder private var content: some View {
        switch message.body {
        case .notDownloaded:
            Text("The text isn't on this phone yet.").foregroundStyle(Color.mute)
        case .text(let text):
            PlainText(text: text)
        case .html(let page):
            // Mail is written for white paper, so in the dark it keeps a white page of its own.
            let dark = scheme == .dark
            MailPage(page: page)
                .padding(dark ? EdgeInsets(top: 20, leading: 16, bottom: 20, trailing: 16) : EdgeInsets())
                .background(.white, in: .rect(cornerRadius: dark ? 12 : 0))
                .padding(.horizontal, dark ? -8 : 0)
        }
    }
}

/// Text as it was written, a paragraph at a time, with its web addresses as links.
struct PlainText: View {
    let text: String
    private static let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue)

    var body: some View {
        let paragraphs = text.replacing("\r\n", with: "\n").split(separator: /\n[ \t]*\n\s*/)
        // Lazy, as looking for links in a long email takes longer than a frame.
        LazyVStack(alignment: .leading, spacing: 16) {
            ForEach(paragraphs.indices, id: \.self) { paragraph in
                Text(Self.linked(String(paragraphs[paragraph]))).lineSpacing(4).textSelection(.enabled)
            }
        }
        .tint(.cta)
    }

    static func linked(_ text: String) -> AttributedString {
        var linked = AttributedString(text)
        for match in detector?.matches(in: text, range: NSRange(text.startIndex..., in: text)) ?? [] {
            guard let url = match.url, MailPage.opens(url), let range = Range(match.range, in: text),
                let place = Range(range, in: linked)
            else { continue }
            linked[place].link = url
            linked[place].underlineStyle = .single
        }
        return linked
    }
}
