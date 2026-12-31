import SwiftUI

/// A file of an email: a tap opens it, and the button beside it shares it, or stops it while it comes.
struct FileRow: View {
    let file: AttachedFile
    let place: Files.Place
    let files: Files
    let get: (Files.Purpose) -> Void

    private var isComing: Bool { files.getting == place && !file.here }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                if file.opens {
                    Button { get(.open) } label: { about }
                        .buttonStyle(.plain)
                        .accessibilityHint("Opens this file")
                } else {
                    about
                }
                if isComing {
                    button(.close, label: "Stop getting \(file.name)", action: files.stop)
                } else {
                    button(.share, label: "Share \(file.name)") { get(.share) }
                }
            }
            if let failure = files.failure, failure.place == place {
                FailureLine(words: failure.words).padding(EdgeInsets(top: 0, leading: 0, bottom: 12, trailing: 16))
            }
        }
    }

    private var about: some View {
        HStack(spacing: 12) {
            Icon(file.icon).foregroundStyle(Color.mute)
            VStack(alignment: .leading, spacing: 2) {
                Text(file.name)
                if isComing {
                    ProgressView(value: Double(min(files.written, file.size)), total: Double(max(file.size, 1)))
                        .accessibilityLabel("Getting \(file.name)")
                        .padding(.vertical, 8)
                } else {
                    Text(file.detail).font(.subheadline).foregroundStyle(Color.mute)
                }
                if !file.opens {
                    Text("This is a program, so Merle doesn't open it.").font(.subheadline).foregroundStyle(Color.mute)
                }
            }
            .multilineTextAlignment(.leading)
            Spacer(minLength: 0)
        }
        .padding(.vertical, 10)
        .frame(minHeight: 56)
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
    }

    private func button(_ icon: ImageResource, label: LocalizedStringKey, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Icon(icon, size: 20).frame(minWidth: 48, minHeight: 48).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}
