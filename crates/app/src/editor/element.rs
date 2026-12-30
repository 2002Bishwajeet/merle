//! Draws the text of an [`Editor`] and takes the mouse in it.

use engine::document::Block;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, AvailableSpace, Bounds, Corners, CursorStyle, DispatchPhase, Element, ElementId,
    ElementInputHandler, Entity, Focusable as _, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Size,
    Style, TextAlign, TextRun, Window, fill, point, relative, size,
};

use super::layout::{Line, Look, Piece};
use super::{Editor, Picture};
use crate::theme;

pub(super) struct EditorElement {
    pub editor: Entity<Editor>,
    pub placeholder: SharedString,
}

/// The room around the text, which GPUI Kit's fields have too.
fn inset(window: &Window) -> Point<Pixels> {
    point(
        theme::text_inset().to_pixels(window.rem_size()),
        theme::text_inset_above(),
    )
}

impl Look {
    fn new(window: &Window, cx: &App) -> Self {
        let style = window.text_style();
        let theme = cx.theme();
        Self {
            font: style.font(),
            size: style.font_size.to_pixels(window.rem_size()),
            line_height: window.line_height(),
            text: style.color,
            muted: theme.muted_foreground,
            link: theme.link,
            misspelt: theme::misspelt(theme),
        }
    }

    fn run(&self, text: &str, muted: bool) -> TextRun {
        TextRun {
            len: text.len(),
            font: self.font.clone(),
            color: if muted { self.muted } else { self.text },
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }
}

impl Element for EditorElement {
    type RequestLayoutState = Look;
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Look) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.min_size.height = relative(1.).into();
        let look = Look::new(window, cx);
        let (editor, drawn) = (self.editor.clone(), look.clone());
        let layout = window.request_measured_layout(style, move |known, available, window, cx| {
            let width = known.width.or(match available.width {
                AvailableSpace::Definite(width) => Some(width),
                AvailableSpace::MinContent | AvailableSpace::MaxContent => None,
            });
            let Some(width) = width else {
                return Size::default();
            };
            let around = inset(window) * 2.;
            let height = editor.update(cx, |editor, _| {
                let height = editor.lay_out(width - around.x, &drawn, window);
                editor.keep_caret_in_view(around.y, height + around.y);
                height
            });
            size(width, height + around.y)
        });
        (layout, look)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        look: &mut Look,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let inset = inset(window);
        self.editor.update(cx, |editor, _| {
            editor.lay_out(bounds.size.width - inset.x * 2., look, window);
            editor.text_origin = bounds.origin + inset;
        });
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        look: &mut Look,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.set_cursor_style(CursorStyle::IBeam, hitbox);
        let focus = self.editor.focus_handle(cx);
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.editor.clone()), cx);
        self.take_mouse(hitbox, window);

        let origin = bounds.origin + inset(window);
        let shows_caret = focus.is_focused(window) && window.is_window_active();
        self.editor.update(cx, |editor, cx| {
            editor.paint(origin, look, window, cx);
            if editor.document.is_empty() && !editor.document.is_formatted() {
                let run = look.run(&self.placeholder, true);
                let line = window
                    .text_system()
                    .shape_line(self.placeholder.clone(), look.size, &[run], None);
                line.paint(origin, look.line_height, TextAlign::Left, None, window, cx)
                    .ok();
            }
            let caret = editor.caret_bounds();
            if shows_caret && editor.drawn_caret != caret {
                editor.drawn_caret = caret;
                window.invalidate_character_coordinates();
            }
            if let Some(caret) =
                caret.filter(|_| shows_caret && editor.blink.shown && editor.selection.is_empty())
            {
                let caret = Bounds::new(caret.origin, size(theme::hairline(), caret.size.height));
                window.paint_quad(fill(caret, cx.theme().caret));
            }
        });
    }
}

impl EditorElement {
    fn take_mouse(&self, hitbox: &Hitbox, window: &mut Window) {
        let (editor, over) = (self.editor.clone(), hitbox.clone());
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && over.is_hovered(window) {
                editor.update(cx, |editor, cx| editor.mouse_down(event, window, cx));
            }
        });
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left) {
                editor.update(cx, |editor, cx| editor.dragged_to(event.position, cx));
            }
        });
        let editor = self.editor.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                editor.update(cx, |editor, _| editor.dragging = None);
            }
        });
    }
}

impl Editor {
    /// Draws the lines in view and the selection behind them.
    fn paint(&self, origin: Point<Pixels>, look: &Look, window: &mut Window, cx: &mut App) {
        let Some(layout) = &self.layout else {
            return;
        };
        let view = window.content_mask().bounds;
        if !self.selection.is_empty() {
            let color = cx.theme().selection;
            for filled in layout.selected(&self.selection) {
                let filled = Bounds::new(origin + filled.origin, filled.size);
                if filled.intersects(&view) {
                    window.paint_quad(fill(filled, color));
                }
            }
        }
        for line in &layout.lines {
            let top = origin.y + line.top;
            if top + line.height < view.top() || top > view.bottom() {
                continue;
            }
            paint_mark(line, point(origin.x, top), look, window, cx);
            for placed in &line.pieces {
                let at = point(origin.x + line.indent(), top + placed.top);
                match &placed.piece {
                    Piece::Text(text) => {
                        text.paint(at, look.line_height, TextAlign::Left, None, window, cx)
                            .ok();
                    }
                    Piece::Image { content_id, size } => {
                        let at = at + point(Pixels::ZERO, theme::inline_image_margin());
                        let bounds = Bounds::new(at, *size);
                        let radii = Corners::all(cx.theme().radius).clamp_radii_for_quad_size(*size);
                        match self.pictures.get(content_id) {
                            Some(Picture::Ready(image)) => {
                                window
                                    .paint_image(bounds, bounds, radii, image.clone(), 0, false)
                                    .ok();
                            }
                            _ => window.paint_quad(fill(bounds, cx.theme().muted).corner_radii(radii)),
                        }
                    }
                }
            }
        }
    }
}

/// The bullet or number before a list item, or the bar beside a quoted line.
fn paint_mark(line: &Line, at: Point<Pixels>, look: &Look, window: &mut Window, cx: &mut App) {
    let mark = match line.block {
        Block::Paragraph => return,
        Block::Quote => {
            let bar = Bounds::new(at, size(theme::quote_bar_width(), line.height));
            window.paint_quad(fill(bar, cx.theme().border));
            return;
        }
        Block::Bullet => SharedString::new_static("\u{2022}"),
        Block::Number => format!("{}.", line.number).into(),
    };
    let run = look.run(&mark, true);
    let mark = window.text_system().shape_line(mark, look.size, &[run], None);
    let x = line.indent() - theme::list_mark_gap() - mark.width();
    mark.paint(
        at + point(x, Pixels::ZERO),
        look.line_height,
        TextAlign::Left,
        None,
        window,
        cx,
    )
    .ok();
}
