import SwiftUI

extension View {
    /// Takes the page's bottom bar away at once when something that brings up the keyboard opens over it. The bar's glass
    /// springs back from the tap for about a second, and on iOS 27.2 that and a rising keyboard can wait for each other for good.
    func bottomBarGone(_ isGone: Bool) -> some View {
        toolbarVisibility(isGone ? .hidden : .automatic, for: .bottomBar).animation(nil, value: isGone)
    }
}
