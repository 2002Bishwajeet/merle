import SwiftUI

/// What a swipe over a row does from either side.
struct Swipes: DynamicProperty {
    @AppStorage("swipeLeading") var leading = RowAction.nothing
    @AppStorage("swipeTrailing") var trailing = RowAction.archive
}
