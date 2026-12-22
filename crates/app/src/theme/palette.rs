//! The colour roles of docs/DESIGN.md ("Colour: roles, palette pending"), one value per role in
//! light and in dark. The GPUI Kit theme keys are derived from these in `super::colors`, so a
//! palette change is a change to [`PALETTE`] alone.

/// A value for every colour role in one appearance, as `#rrggbb`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Roles {
    /// The top bar, the sidebar, the onboarding page.
    pub frame: &'static str,
    /// The mail sheet, popovers, dialogs.
    pub sheet: &'static str,
    /// Inputs, the search field, settings panels, the remote-content bar, loading bars.
    pub field: &'static str,
    /// Dividers, row rules, the sheet edge, input and outline-button borders.
    pub line: &'static str,
    /// Primary text, unread rows, the focus ring, the active tab underline.
    pub ink: &'static str,
    /// Secondary text: read rows, snippets, meta, group labels, icons.
    pub mute: &'static str,
    /// The selected row (the cursor), the active nav pill.
    pub selected: &'static str,
    /// Hover, pressed, checked rows.
    pub active: &'static str,
    /// Key-hint chips. GPUI Kit's `Kbd` draws on `muted.background`, which `field` sets, so
    /// this equals `field` until GPUI Kit has a key of its own for it.
    pub kbd: &'static str,
    /// Label chips, the folder chip, the thread count.
    pub chip: &'static str,
    /// Compose, the one filled button per screen, toggles on, the mark.
    pub cta: &'static str,
    /// Text on `cta`.
    pub cta_ink: &'static str,
    /// The unread dot. The dot draws GPUI Kit's `primary`, which `cta` sets, so this equals
    /// `cta` until GPUI Kit has a key of its own for it.
    pub unread_dot: &'static str,
    /// A valid signature, "Saved".
    pub ok: &'static str,
    /// `label-1` to `label-4`: user label colours and sender avatar tints.
    pub labels: [&'static str; 4],
    /// Errors, a failed signature, confirmed destruction.
    pub error: &'static str,
}

/// The light and dark sets, which swap as one, and Dusk, the alternative dark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub light: Roles,
    pub dark: Roles,
    pub dusk: Roles,
}

/// Placeholder values until the owner picks warm or graphite monotone (DESIGN.md): the neutral
/// greys the app had before the role table, with the Blue accent in `cta` and `unread_dot`, and
/// tints of the accent options for the labels.
pub const PALETTE: Palette = Palette {
    light: Roles {
        frame: "#f7f8fa",
        sheet: "#ffffff",
        field: "#f1f3f6",
        line: "#e3e6eb",
        ink: "#15171c",
        mute: "#5f6573",
        selected: "#e6e9ef",
        active: "#f1f3f6",
        kbd: "#f1f3f6",
        chip: "#eceef2",
        cta: "#2563eb",
        cta_ink: "#ffffff",
        unread_dot: "#2563eb",
        ok: "#15803d",
        labels: ["#dbeafe", "#dcfce7", "#ffedd5", "#e5e7eb"],
        error: "#c92a2a",
    },
    dark: Roles {
        frame: "#1b1c21",
        sheet: "#16171b",
        field: "#23252b",
        line: "#2a2c33",
        ink: "#e9ebf0",
        mute: "#9ba1ad",
        selected: "#2a2d35",
        active: "#23252b",
        kbd: "#23252b",
        chip: "#26282e",
        cta: "#2563eb",
        cta_ink: "#ffffff",
        unread_dot: "#2563eb",
        ok: "#4ade80",
        labels: ["#1e3a8a", "#14532d", "#7c2d12", "#374151"],
        error: "#f06a6a",
    },
    dusk: Roles {
        frame: "#0f1318",
        sheet: "#151a21",
        field: "#1b2129",
        line: "#29303a",
        ink: "#eff2f6",
        mute: "#a0a8b3",
        selected: "#1e3350",
        active: "#1f252e",
        kbd: "#1b2129",
        chip: "#252b34",
        cta: "#8db8e8",
        cta_ink: "#0e1a2b",
        unread_dot: "#8db8e8",
        ok: "#4ade80",
        labels: ["#1e3a8a", "#14532d", "#7c2d12", "#374151"],
        error: "#f06a6a",
    },
};
