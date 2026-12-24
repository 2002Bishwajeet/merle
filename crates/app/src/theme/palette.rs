//! The colour roles of docs/DESIGN.md ("Colour: roles"), one value per role in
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
    /// Primary text.
    pub ink: &'static str,
    /// Secondary text: snippets, meta, group labels, icons.
    pub mute: &'static str,
    /// Checked rows, the active nav pill.
    pub selected: &'static str,
    /// Hover, pressed.
    pub active: &'static str,
    /// Key-hint chips. GPUI Kit's `Kbd` draws on `muted.background`, which `field` sets, so
    /// this equals `field` until GPUI Kit has a key of its own for it.
    pub kbd: &'static str,
    /// Label chips, the folder chip, the thread count.
    pub chip: &'static str,
    /// The one filled button per screen, the focus ring, checks, toggles on, the active tab
    /// underline, the mark.
    pub cta: &'static str,
    /// Text on `cta`.
    pub cta_ink: &'static str,
    /// The unread dot. The dot draws GPUI Kit's `primary`, which `cta` sets, so this equals
    /// `cta` until GPUI Kit has a key of its own for it.
    pub unread_dot: &'static str,
    /// A valid signature, "Saved".
    pub ok: &'static str,
    /// `label-1` to `label-4`: user label colours.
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

/// The owner's palette (docs/DESIGN.md, "Colour: roles"): Aegean ink on cool paper, and a
/// near-black dark where Aegean is only the accent.
pub const PALETTE: Palette = Palette {
    light: Roles {
        frame: "#f5f7fa",
        sheet: "#ffffff",
        field: "#edf1f6",
        line: "#e2e7ee",
        ink: "#19202a",
        mute: "#57616e",
        selected: "#e3ecf6",
        active: "#e9eef4",
        kbd: "#edf1f6",
        chip: "#eaeef4",
        cta: "#1f5fa6",
        cta_ink: "#ffffff",
        unread_dot: "#1f5fa6",
        ok: "#2e5e4e",
        labels: ["#dfece6", "#f3e0e3", "#e9ebdc", "#dce7f3"],
        error: "#a8202a",
    },
    dark: Roles {
        frame: "#0b0c0e",
        sheet: "#131417",
        field: "#1a1c20",
        line: "#24262b",
        ink: "#ececee",
        mute: "#9a9ca3",
        selected: "#1a1e25",
        active: "#1b1d21",
        kbd: "#1a1c20",
        chip: "#202227",
        cta: "#9cc3ee",
        cta_ink: "#0b1726",
        unread_dot: "#9cc3ee",
        ok: "#6fb39a",
        labels: ["#16211d", "#25171b", "#1f2118", "#1c2533"],
        error: "#f2a7a7",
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
        ok: "#6fb39a",
        labels: ["#16211d", "#25171b", "#1f2118", "#1c2533"],
        error: "#f2a7a7",
    },
};

/// A sender's avatar: its fill and its initial, `avatar-1` to `avatar-4`.
pub type Avatars = [(&'static str, &'static str); 4];

/// Green, burgundy, olive and blue on paper.
pub const LIGHT_AVATARS: Avatars = [
    ("#d3e5dc", "#2e5e4e"),
    ("#f1d9dc", "#7a1f2b"),
    ("#dfe6cf", "#4f552d"),
    ("#d2e2f3", "#1b558f"),
];

/// The same four in Dark and Dusk.
pub const DARK_AVATARS: Avatars = [
    ("#1f3b31", "#a6d8c4"),
    ("#46242c", "#efb9c0"),
    ("#323a20", "#d0d7a4"),
    ("#203a57", "#b9d6f5"),
];
