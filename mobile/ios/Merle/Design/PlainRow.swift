import SwiftUI

extension View {
    /// A row of a list that brings its own look.
    func plainRow() -> some View {
        listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(Color.clear)
    }
}
