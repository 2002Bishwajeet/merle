import PhotosUI
import SwiftUI

/// What goes with the message: files, formatting, encryption; and throwing it away.
struct ToolsBar: View {
    let composer: Composer
    let format: () -> Void
    let discard: () -> Void
    @State private var picksFile = false
    @State private var picksPhoto = false
    @State private var photos: [PhotosPickerItem] = []

    var body: some View {
        HStack(spacing: 0) {
            Menu {
                Button("Photos") { picksPhoto = true }
                Button("Files") { picksFile = true }
            } label: {
                Icon(.paperclip).foregroundStyle(Color.ink).frame(minWidth: 44, minHeight: 44).contentShape(.rect)
            }
            .accessibilityLabel("Attach")
            if !composer.draft.plain { BarButton(title: "Formatting", icon: .type, action: format) }
            encryption
            Spacer(minLength: 0)
            BarButton(title: "Delete draft", icon: .trash, action: discard)
        }
        .fileImporter(isPresented: $picksFile, allowedContentTypes: [.item], allowsMultipleSelection: true) { picked in
            switch picked {
            case .success(let files): Task { for file in files { await composer.attach(file) } }
            case .failure(let error): composer.fail(error.words)
            }
        }
        // As JPEG where a photo isn't one, which every mail app opens.
        .photosPicker(isPresented: $picksPhoto, selection: $photos, preferredItemEncoding: .compatible)
        .onChange(of: photos) {
            let picked = photos
            guard !picked.isEmpty else { return }
            photos = []
            Task { for photo in picked { await attach(photo) } }
        }
    }

    private var encryption: some View {
        let encrypted = composer.state.encrypted
        let words: LocalizedStringKey = encrypted ? "Encrypted" : "Not encrypted"
        return Menu {
            Toggle("Encrypt", isOn: Binding { encrypted } set: { on in Task { await composer.encrypt(on) } })
                .disabled(!encrypted && !composer.state.canEncrypt)
        } label: {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) {
                    Icon(.lock, size: 18)
                    Text(words).font(.subheadline).lineLimit(1).fixedSize()
                    Icon(.chevronDown, size: 14)
                }
                .padding(.horizontal, 8)
                Icon(.lock).frame(minWidth: 44)
            }
            .foregroundStyle(encrypted ? Color.ok : Color.mute)
            .frame(minHeight: 44)
            .contentShape(.rect)
        }
        .accessibilityLabel(words)
    }

    private func attach(_ photo: PhotosPickerItem) async {
        do {
            guard let file = try await photo.loadTransferable(type: PickedPhoto.self)?.file else { return }
            await composer.attach(file)
            try FileManager.default.removeItem(at: file.deletingLastPathComponent())
        } catch {
            composer.fail(error.words)
        }
    }
}
