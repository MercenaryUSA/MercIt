//! Toolbar layout and hit-testing (platform independent). All sizes are given in
//! DIPs and multiplied by the DPI scale of the monitor the toolbar lands on.

use crate::annotation::{Tool, PALETTE};
use crate::geometry::{PointF, RectF};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Tool(Tool),
    Undo,
    Redo,
    Copy,
    Save,
    Close,
    Swatch(usize),
    SizeDown,
    SizeUp,
    Fill,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub button: Button,
    pub rect: RectF,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub panel: RectF,
    pub items: Vec<Item>,
    pub separators: Vec<RectF>,
    pub size_label: RectF,
    pub scale: f32,
}

const BTN: f32 = 30.0;
const GAP: f32 = 2.0;
const PAD: f32 = 5.0;
const SEP: f32 = 9.0;
const SWATCH: f32 = 22.0;
const LABEL: f32 = 40.0;
const MARGIN: f32 = 8.0;

enum Slot {
    B(Button, f32),
    Sep,
    Label,
}

fn row1() -> Vec<Slot> {
    let mut v: Vec<Slot> = Tool::ALL
        .iter()
        .map(|t| Slot::B(Button::Tool(*t), BTN))
        .collect();
    // Separate the privacy tools from the drawing tools.
    v.insert(8, Slot::Sep);
    v.push(Slot::Sep);
    v.push(Slot::B(Button::Undo, BTN));
    v.push(Slot::B(Button::Redo, BTN));
    v.push(Slot::Sep);
    v.push(Slot::B(Button::Copy, BTN));
    v.push(Slot::B(Button::Save, BTN));
    v.push(Slot::B(Button::Close, BTN));
    v
}

fn row2(show_fill: bool) -> Vec<Slot> {
    let mut v: Vec<Slot> = (0..PALETTE.len())
        .map(|i| Slot::B(Button::Swatch(i), SWATCH))
        .collect();
    v.push(Slot::Sep);
    v.push(Slot::B(Button::SizeDown, BTN));
    v.push(Slot::Label);
    v.push(Slot::B(Button::SizeUp, BTN));
    if show_fill {
        v.push(Slot::Sep);
        v.push(Slot::B(Button::Fill, BTN));
    }
    v
}

fn row_width(row: &[Slot]) -> f32 {
    let w: f32 = row
        .iter()
        .map(|s| match s {
            Slot::B(_, w) => *w,
            Slot::Sep => SEP,
            Slot::Label => LABEL,
        })
        .sum();
    w + GAP * (row.len().saturating_sub(1)) as f32
}

/// Compute the toolbar position for a selection. `monitor` is the monitor (in
/// image space) that should contain the toolbar.
pub fn layout(selection: RectF, monitor: RectF, scale: f32, show_fill: bool) -> Layout {
    let r1 = row1();
    let r2 = row2(show_fill);
    let w = (row_width(&r1).max(row_width(&r2)) + 2.0 * PAD) * scale;
    let h = (2.0 * BTN + GAP * 2.0 + 2.0 * PAD) * scale;
    let m = MARGIN * scale;

    // Below the selection, then above it, then inside its bottom edge.
    let mut y = selection.bottom + m;
    if y + h > monitor.bottom - m {
        y = selection.top - m - h;
        if y < monitor.top + m {
            y = (selection.bottom - m - h).min(monitor.bottom - m - h);
        }
    }
    let y = y.clamp(
        monitor.top + m,
        (monitor.bottom - m - h).max(monitor.top + m),
    );
    let x = selection.left.clamp(
        monitor.left + m,
        (monitor.right - m - w).max(monitor.left + m),
    );

    let panel = RectF::new(x, y, x + w, y + h);
    let mut items = Vec::new();
    let mut separators = Vec::new();
    let mut size_label = RectF::default();
    for (row_idx, row) in [r1, r2].iter().enumerate() {
        let top = y + (PAD + row_idx as f32 * (BTN + GAP * 2.0)) * scale;
        let mut cx = x + PAD * scale;
        for slot in row {
            let sw = match slot {
                Slot::B(_, w) => *w,
                Slot::Sep => SEP,
                Slot::Label => LABEL,
            } * scale;
            let rect = RectF::new(cx, top, cx + sw, top + BTN * scale);
            match slot {
                Slot::B(b, _) => items.push(Item { button: *b, rect }),
                Slot::Sep => separators.push(rect),
                Slot::Label => size_label = rect,
            }
            cx += sw + GAP * scale;
        }
    }
    Layout {
        panel,
        items,
        separators,
        size_label,
        scale,
    }
}

impl Layout {
    pub fn hit(&self, p: PointF) -> Option<Button> {
        self.items
            .iter()
            .find(|i| i.rect.contains(p))
            .map(|i| i.button)
    }
    pub fn rect_of(&self, b: Button) -> Option<RectF> {
        self.items.iter().find(|i| i.button == b).map(|i| i.rect)
    }
}

pub fn tooltip(b: Button, key_for: impl Fn(Tool) -> char) -> String {
    match b {
        Button::Tool(t) => format!("{} ({})", t.label(), key_for(t)),
        Button::Undo => "Undo (Ctrl+Z)".into(),
        Button::Redo => "Redo (Ctrl+Y)".into(),
        Button::Copy => "Copy and close (Enter / Ctrl+C)".into(),
        Button::Save => "Save as... (Ctrl+S)".into(),
        Button::Close => "Cancel (Esc)".into(),
        Button::Swatch(_) => "Colour".into(),
        Button::SizeDown => "Smaller / less intense (-)".into(),
        Button::SizeUp => "Larger / more intense (+)".into(),
        Button::Fill => "Filled shape (F)".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: RectF = RectF::new(0.0, 0.0, 1920.0, 1080.0);

    #[test]
    fn placed_below_selection_when_room() {
        let sel = RectF::new(100.0, 100.0, 500.0, 400.0);
        let l = layout(sel, MON, 1.0, false);
        assert!(l.panel.top >= sel.bottom);
        assert_eq!(l.panel.left, 100.0);
    }

    #[test]
    fn flips_above_near_bottom_edge() {
        let sel = RectF::new(100.0, 700.0, 500.0, 1070.0);
        let l = layout(sel, MON, 1.0, false);
        assert!(l.panel.bottom <= sel.top);
    }

    #[test]
    fn inside_when_selection_fills_monitor() {
        let l = layout(MON, MON, 1.5, true);
        assert!(l.panel.top >= MON.top && l.panel.bottom <= MON.bottom);
        assert!(l.panel.left >= MON.left && l.panel.right <= MON.right);
    }

    #[test]
    fn stays_on_monitor_with_negative_coordinates() {
        let mon = RectF::new(-1920.0, -200.0, 0.0, 880.0);
        let sel = RectF::new(-300.0, 100.0, -10.0, 300.0);
        let l = layout(sel, mon, 1.25, false);
        assert!(l.panel.right <= mon.right && l.panel.left >= mon.left);
    }

    #[test]
    fn hit_testing_and_scaling() {
        let sel = RectF::new(100.0, 100.0, 500.0, 400.0);
        let l1 = layout(sel, MON, 1.0, false);
        let l2 = layout(sel, MON, 2.0, false);
        assert!((l2.panel.width() - 2.0 * l1.panel.width()).abs() < 0.01);
        let r = l1.rect_of(Button::Tool(Tool::Blur)).unwrap();
        let c = PointF::new((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
        assert_eq!(l1.hit(c), Some(Button::Tool(Tool::Blur)));
        assert!(l1.rect_of(Button::Fill).is_none());
        assert!(layout(sel, MON, 1.0, true).rect_of(Button::Fill).is_some());
    }
}
