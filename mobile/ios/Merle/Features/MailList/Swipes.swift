import SwiftUI

/// What a swipe over a row does from either side.
struct Swipes: DynamicProperty {
    @AppStorage("swipeLeading", store: .ofThisPhone) var leading = RowAction.nothing
    @AppStorage("swipeTrailing", store: .ofThisPhone) var trailing = RowAction.archive
}
