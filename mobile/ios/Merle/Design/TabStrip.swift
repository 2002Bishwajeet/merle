import SwiftUI

/// Tabs above a list. The chosen one is a drop of tinted glass that slides to the next.
struct TabStrip<Tab: Hashable & Sendable>: View {
    let tabs: [Tab]
    let selected: Tab?
    let name: (Tab) -> String
    let choose: (Tab) -> Void
    @Namespace private var glass
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ScrollViewReader { scroll in
            ScrollView(.horizontal) {
                GlassEffectContainer {
                    HStack(spacing: 4) {
                        ForEach(tabs, id: \.self) { tab in
                            let isSelected = tab == selected
                            Button { choose(tab) } label: {
                                Text(name(tab))
                                    .font(.subheadline)
                                    .fontWeight(isSelected ? .semibold : .medium)
                                    .foregroundStyle(isSelected ? Color.ctaInk : Color.ink)
                                    .padding(.horizontal, 14)
                                    .frame(minHeight: 36)
                                    .glassEffect(isSelected ? .regular.tint(.cta).interactive() : .identity, in: .capsule)
                                    .glassEffectID(tab, in: glass)
                                    .frame(minHeight: 44)
                                    .contentShape(.rect)
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(isSelected ? .isSelected : [])
                            .id(tab)
                        }
                    }
                    .padding(.horizontal, 16)
                }
            }
            .scrollIndicators(.hidden)
            .scrollClipDisabled()
            .onChange(of: selected) { _, tab in withAnimation(reduceMotion ? nil : .snappy) { scroll.scrollTo(tab) } }
        }
        .animation(reduceMotion ? nil : .snappy, value: selected)
    }
}
