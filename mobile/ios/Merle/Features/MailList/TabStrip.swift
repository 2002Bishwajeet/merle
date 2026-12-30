import SwiftUI

/// The Inbox's tabs. The chosen one is a drop of tinted glass that slides to the next.
struct TabStrip: View {
    let tabs: [InboxTab]
    let selected: InboxTab?
    let choose: (InboxTab) -> Void
    @Namespace private var glass
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ScrollViewReader { scroll in
            ScrollView(.horizontal) {
                GlassEffectContainer {
                    HStack(spacing: 4) {
                        ForEach(tabs, id: \.id) { tab in
                            let isSelected = tab == selected
                            Button { choose(tab) } label: {
                                Text(tab.name)
                                    .font(.subheadline)
                                    .fontWeight(isSelected ? .semibold : .medium)
                                    .foregroundStyle(isSelected ? Color.ctaInk : Color.ink)
                                    .padding(.horizontal, 14)
                                    .frame(minHeight: 36)
                                    .glassEffect(isSelected ? .regular.tint(.cta).interactive() : .identity, in: .capsule)
                                    .glassEffectID(tab.id, in: glass)
                                    .frame(minHeight: 44)
                                    .contentShape(.rect)
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(isSelected ? .isSelected : [])
                            .id(tab.id)
                        }
                    }
                    .padding(.horizontal, 16)
                }
            }
            .scrollIndicators(.hidden)
            .scrollClipDisabled()
            .onChange(of: selected?.id) { _, id in withAnimation(reduceMotion ? nil : .snappy) { scroll.scrollTo(id) } }
        }
        .animation(reduceMotion ? nil : .snappy, value: selected?.id)
    }
}
