import SwiftUI

/// The code Merle is made of, with its licences. Swift adds nothing to it but what comes with the system.
struct LicencesView: View {
    @State private var libraries: [IncludedCode] = []
    @State private var notices: [LicenceNotice] = []

    var body: some View {
        List {
            Group {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Licences").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
                    Text("The libraries in this app, by name. The app itself uses only Apple's own on this iPhone.")
                        .font(.subheadline)
                        .foregroundStyle(Color.mute)
                }
                ForEach(libraries, id: \.self) { library in
                    entry(Text(verbatim: "\(library.name) \(library.version)"), Text(verbatim: library.licence))
                }
                // Two can say the same.
                ForEach(Array(notices.enumerated()), id: \.offset) { _, notice in
                    switch notice {
                    case .heading(let words): Text(verbatim: words).font(.headline).padding(.top, 12).accessibilityAddTraits(.isHeader)
                    case .words(let words): Text(words).font(.subheadline).foregroundStyle(Color.mute)
                    case .code(let source, let licence): entry(Text(source), Text(licence))
                    }
                }
            }
            .listRowSeparator(.hidden)
            .listRowBackground(Color.sheet)
            .listRowInsets(EdgeInsets(top: 6, leading: 20, bottom: 6, trailing: 20))
        }
        .listStyle(.insetGrouped)
        .listSectionMargins(.horizontal, 8)
        .contentMargins(.top, 8, for: .scrollContent)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 0)
        .cardPage(String(localized: "Licences"))
        .task {
            (libraries, notices) = (try? await blocking { (includedCode(), LicenceNotice.all(in: thirdPartyNotices())) }) ?? ([], [])
        }
    }

    private func entry(_ name: Text, _ licence: Text) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            name.font(.subheadline)
            licence.font(.footnote).foregroundStyle(Color.mute)
        }
        .tint(.cta)
        .accessibilityElement(children: .combine)
    }
}
