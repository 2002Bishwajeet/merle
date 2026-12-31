package email.merle.android.data

import email.merle.core.Accent
import email.merle.core.Appearance
import email.merle.core.Density
import email.merle.core.Looks

private const val LOOKS = "looks"
private const val APPEARANCE = "appearance"
private const val ACCENT = "accent"
private const val DENSITY = "density"

/** How Merle looks until something else is chosen. */
val usualLooks = Looks(Appearance.SYSTEM, Accent.BLUE, Density.COMFORTABLE)

/** The copy of the store's looks that the first frame is drawn with, before the store is open. */
var Preferences.looks: Looks
    get() {
        val kept = load(LOOKS)
        return Looks(
            Appearance.entries.firstOrNull { it.name == kept[APPEARANCE] } ?: usualLooks.appearance,
            Accent.entries.firstOrNull { it.name == kept[ACCENT] } ?: usualLooks.accent,
            Density.entries.firstOrNull { it.name == kept[DENSITY] } ?: usualLooks.density,
        )
    }
    set(looks) = save(LOOKS, mapOf(APPEARANCE to looks.appearance.name, ACCENT to looks.accent.name, DENSITY to looks.density.name))
