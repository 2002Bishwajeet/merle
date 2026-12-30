import SwiftUI

struct WelcomeView: View {
    let start: () -> Void
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.verticalSizeClass) private var height
    @ScaledMetric(relativeTo: .largeTitle) private var titleSize = 40.0

    /// The words lie over the etching when they are large or the phone is on its side.
    private var isUnderWords: Bool { textSize.isAccessibilitySize || height == .compact }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Image(.wordmark).resizable().scaledToFit().frame(height: 44).accessibilityLabel("Merle")
                Text("Open code.\nSealed letters.")
                    .font(.system(size: titleSize, weight: .semibold))
                    .padding(.top, 40)
                    .accessibilityAddTraits(.isHeader)
                Text("All your mail in one fast inbox, encrypted on this iPhone.")
                    .frame(maxWidth: height == .compact ? 560 : 320, alignment: .leading)
                    .padding(.top, 16)
            }
            .padding(EdgeInsets(top: 40, leading: 24, bottom: 24, trailing: 24))
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollBounceBehavior(.basedOnSize)
        .safeAreaInset(edge: .bottom) {
            MainButton("Get started", action: start).padding(EdgeInsets(top: 8, leading: 24, bottom: 16, trailing: 24))
        }
        .foregroundStyle(Color.ink)
        .background {
            Color.frame
                .overlay(alignment: .bottom) {
                    Image(.welcome)
                        .resizable()
                        .scaledToFill()
                        .opacity(isUnderWords ? 0.25 : 1)
                        .accessibilityHidden(true)
                }
                .clipped()
                .ignoresSafeArea()
        }
    }
}
