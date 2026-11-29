//! Capture-session interaction logic, independent of Win32 so it can be tested.
//!
//! The overlay window translates window messages into calls on [`Session`] and
//! executes the returned [`Outcome`]. Everything is in image space (see
//! [`crate::geometry`]).

use crate::annotation::{Annotation, Color, Document, ResizeKind, Shape, Tool, PALETTE};
use crate::geometry::{
    constrain_45, constrain_square, hit_handle, resize_rect, Handle, PointF, RectF, RectI,
};
use crate::toolbar::{self, Button, Layout};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Monitor {
    /// Monitor bounds in image space.
    pub rect: RectI,
    pub dpi: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// No region chosen yet: crosshair, drag to select.
    Selecting,
    /// A region exists; annotation tools are active.
    Annotating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Copy,
    Save,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Nothing,
    Redraw,
    Command(Command),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Escape,
    Enter,
    Delete,
    Back,
    Left,
    Right,
    Up,
    Down,
    Plus,
    Minus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorKind {
    Cross,
    Arrow,
    Move,
    SizeNwse,
    SizeNesw,
    SizeWe,
    SizeNs,
    IBeam,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolPrefs {
    pub color: Color,
    pub size: f32,
    pub filled: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Drag {
    None,
    NewSelection {
        start: PointF,
    },
    MoveSelection {
        start: PointF,
        orig: RectI,
    },
    ResizeSelection {
        handle: Handle,
        orig: RectI,
    },
    Draw {
        start: PointF,
    },
    MoveAnn {
        id: u64,
        last: PointF,
    },
    ResizeAnn {
        id: u64,
        handle: Handle,
        orig: RectF,
    },
    MoveEndpoint {
        id: u64,
        index: usize,
    },
}

#[derive(Clone, Debug)]
pub struct TextEdit {
    pub ann: Annotation,
    /// Index in the document when editing an existing annotation.
    restore_index: Option<usize>,
}

pub type MeasureFn = Box<dyn Fn(&str, f32) -> (f32, f32)>;

pub struct Session {
    pub bounds: RectI,
    pub monitors: Vec<Monitor>,
    pub phase: Phase,
    pub selection: RectI,
    pub doc: Document,
    pub tool: Tool,
    pub prefs: HashMap<Tool, ToolPrefs>,
    pub selected: Option<u64>,
    pub draft: Option<Annotation>,
    pub editing: Option<TextEdit>,
    pub cursor: PointF,
    pub hover: Option<Button>,
    pub show_toolbar: bool,
    pub tool_keys: HashMap<Tool, char>,
    drag: Drag,
    measure: MeasureFn,
}

impl Session {
    pub fn new(
        bounds: RectI,
        monitors: Vec<Monitor>,
        tool: Tool,
        prefs: HashMap<Tool, ToolPrefs>,
        tool_keys: HashMap<Tool, char>,
        measure: MeasureFn,
    ) -> Self {
        Self {
            bounds,
            monitors,
            phase: Phase::Selecting,
            selection: RectI::default(),
            doc: Document::new(),
            tool,
            prefs,
            selected: None,
            draft: None,
            editing: None,
            cursor: PointF::default(),
            hover: None,
            show_toolbar: true,
            tool_keys,
            drag: Drag::None,
            measure,
        }
    }

    /// Start directly in annotation mode with a preset region (monitor, window or
    /// whole-desktop capture).
    pub fn preselect(&mut self, r: RectI) {
        let r = r.intersect(&self.bounds);
        if !r.is_empty() {
            self.selection = r;
            self.phase = Phase::Annotating;
        }
    }

    // ----- queries used by the renderer -----

    /// The selection to display, including one being dragged out.
    pub fn visible_selection(&self) -> Option<RectI> {
        match (&self.drag, self.phase) {
            (Drag::NewSelection { start }, _) => Some(self.rect_between(*start, self.cursor)),
            (_, Phase::Annotating) => Some(self.selection),
            _ => None,
        }
    }

    pub fn is_dragging_selection(&self) -> bool {
        matches!(
            self.drag,
            Drag::NewSelection { .. } | Drag::MoveSelection { .. } | Drag::ResizeSelection { .. }
        )
    }

    pub fn is_dragging(&self) -> bool {
        self.drag != Drag::None
    }

    pub fn monitor_at(&self, p: PointF) -> Monitor {
        let (x, y) = (p.x as i32, p.y as i32);
        self.monitors
            .iter()
            .find(|m| m.rect.contains(x, y))
            .or_else(|| {
                self.monitors.iter().min_by_key(|m| {
                    let (cx, cy) = m.rect.center();
                    (cx - x).unsigned_abs() as u64 + (cy - y).unsigned_abs() as u64
                })
            })
            .copied()
            .unwrap_or(Monitor {
                rect: self.bounds,
                dpi: 96,
            })
    }

    pub fn scale_at(&self, p: PointF) -> f32 {
        self.monitor_at(p).dpi as f32 / 96.0
    }

    fn selection_scale(&self) -> f32 {
        let s = self.selection.to_f();
        self.scale_at(PointF::new((s.left + s.right) / 2.0, s.bottom))
    }

    pub fn toolbar(&self) -> Option<Layout> {
        if self.phase != Phase::Annotating || !self.show_toolbar || self.is_dragging_selection() {
            return None;
        }
        let s = self.selection.to_f();
        let anchor = PointF::new((s.left + s.right) / 2.0, s.bottom);
        let mon = self.monitor_at(anchor);
        let scale = mon.dpi as f32 / 96.0;
        Some(toolbar::layout(
            s,
            mon.rect.to_f(),
            scale,
            self.fill_applicable(),
        ))
    }

    fn fill_applicable(&self) -> bool {
        self.selected_annotation()
            .map(|a| a.tool().supports_fill())
            .unwrap_or(self.tool.supports_fill())
    }

    pub fn selected_annotation(&self) -> Option<&Annotation> {
        self.selected.and_then(|id| self.doc.get(id))
    }

    /// The tool whose properties the contextual controls currently edit.
    pub fn context_tool(&self) -> Tool {
        self.selected_annotation()
            .map(|a| a.tool())
            .unwrap_or(self.tool)
    }

    pub fn context_color(&self) -> Option<Color> {
        if let Some(a) = self.selected_annotation() {
            return a.tool().uses_color().then_some(a.color);
        }
        self.tool.uses_color().then(|| self.pref(self.tool).color)
    }

    pub fn context_size(&self) -> Option<f32> {
        if let Some(a) = self.selected_annotation() {
            return Some(a.size());
        }
        (self.tool != Tool::Select).then(|| self.pref(self.tool).size)
    }

    pub fn context_filled(&self) -> bool {
        match self.selected_annotation().map(|a| &a.shape) {
            Some(Shape::Rect { filled, .. } | Shape::Ellipse { filled, .. }) => *filled,
            _ => self.pref(self.tool).filled,
        }
    }

    pub fn pref(&self, t: Tool) -> ToolPrefs {
        self.prefs.get(&t).copied().unwrap_or(ToolPrefs {
            color: PALETTE[0],
            size: 4.0,
            filled: false,
        })
    }

    fn pref_mut(&mut self, t: Tool) -> &mut ToolPrefs {
        let d = self.pref(t);
        self.prefs.entry(t).or_insert(d)
    }

    pub fn cursor_kind(&self) -> CursorKind {
        let p = self.cursor;
        match &self.drag {
            Drag::MoveSelection { .. } | Drag::MoveAnn { .. } => return CursorKind::Move,
            Drag::ResizeSelection { handle, .. } | Drag::ResizeAnn { handle, .. } => {
                return handle_cursor(*handle)
            }
            Drag::NewSelection { .. } | Drag::Draw { .. } | Drag::MoveEndpoint { .. } => {
                return CursorKind::Cross
            }
            Drag::None => {}
        }
        if self.phase == Phase::Selecting {
            return CursorKind::Cross;
        }
        if self.toolbar().is_some_and(|l| l.panel.contains(p)) {
            return CursorKind::Arrow;
        }
        if let Some(h) = self.annotation_handle_at(p) {
            return match h {
                AnnHandle::Box(h) => handle_cursor(h),
                AnnHandle::Endpoint(_) => CursorKind::SizeNwse,
            };
        }
        if let Some(h) = hit_handle(&self.selection.to_f(), p, self.handle_radius()) {
            return handle_cursor(h);
        }
        match self.tool {
            Tool::Select => {
                if self.doc.hit_test(p, self.hit_tolerance()).is_some()
                    || self.selection.to_f().contains(p)
                {
                    CursorKind::Move
                } else {
                    CursorKind::Cross
                }
            }
            Tool::Text => CursorKind::IBeam,
            _ => CursorKind::Cross,
        }
    }

    fn handle_radius(&self) -> f32 {
        7.0 * self.scale_at(self.cursor)
    }
    fn hit_tolerance(&self) -> f32 {
        4.0 * self.scale_at(self.cursor)
    }

    fn rect_between(&self, a: PointF, b: PointF) -> RectI {
        RectF::from_points(a, b).snap_out().intersect(&self.bounds)
    }

    // ----- tools and properties -----

    pub fn set_tool(&mut self, t: Tool) -> Outcome {
        self.commit_text();
        self.tool = t;
        if t != Tool::Select {
            self.selected = None;
        }
        Outcome::Redraw
    }

    fn set_color(&mut self, c: Color) {
        if let Some(id) = self.selected {
            let uses = self.doc.get(id).is_some_and(|a| a.tool().uses_color());
            if uses {
                self.doc.modify(id, |a| a.color = c);
            }
            return;
        }
        if let Some(e) = &mut self.editing {
            e.ann.color = c;
        }
        if self.tool.uses_color() {
            self.pref_mut(self.tool).color = c;
        }
    }

    fn step_size(&mut self, dir: f32) {
        let t = self.context_tool();
        let (lo, hi, step) = t.size_range();
        let clamp = |v: f32| (v + dir * step).clamp(lo, hi);
        if let Some(id) = self.selected {
            let measure = &self.measure;
            self.doc.modify(id, |a| {
                a.set_size(clamp(a.size()));
                if let Shape::Text {
                    text, size, extent, ..
                } = &mut a.shape
                {
                    *extent = measure(text, *size);
                }
            });
            return;
        }
        if t == Tool::Select {
            return;
        }
        let p = self.pref_mut(t);
        p.size = clamp(p.size);
        if let Some(e) = &mut self.editing {
            e.ann.set_size(clamp(e.ann.size()));
            self.remeasure_editing();
        }
    }

    fn toggle_fill(&mut self) {
        if let Some(id) = self.selected {
            self.doc.modify(id, |a| {
                if let Shape::Rect { filled, .. } | Shape::Ellipse { filled, .. } = &mut a.shape {
                    *filled = !*filled;
                }
            });
        } else if self.tool.supports_fill() {
            let p = self.pref_mut(self.tool);
            p.filled = !p.filled;
        }
    }

    // ----- undo -----

    pub fn undo(&mut self) -> Outcome {
        self.commit_text();
        self.doc.undo();
        self.validate_selected();
        Outcome::Redraw
    }

    pub fn redo(&mut self) -> Outcome {
        self.commit_text();
        self.doc.redo();
        self.validate_selected();
        Outcome::Redraw
    }

    fn validate_selected(&mut self) {
        if self.selected.is_some_and(|id| self.doc.get(id).is_none()) {
            self.selected = None;
        }
    }

    // ----- text editing -----

    fn begin_text(&mut self, at: PointF) {
        let pref = self.pref(Tool::Text);
        let id = self.doc.allocate_id();
        self.editing = Some(TextEdit {
            ann: Annotation {
                id,
                shape: Shape::Text {
                    origin: at,
                    text: String::new(),
                    size: pref.size,
                    extent: (0.0, 0.0),
                },
                color: pref.color,
                width: 1.0,
            },
            restore_index: None,
        });
        self.remeasure_editing();
    }

    fn edit_existing_text(&mut self, id: u64) {
        let Some(idx) = self.doc.items.iter().position(|a| a.id == id) else {
            return;
        };
        self.doc.checkpoint();
        let ann = self.doc.items.remove(idx);
        self.selected = None;
        self.editing = Some(TextEdit {
            ann,
            restore_index: Some(idx),
        });
    }

    fn remeasure_editing(&mut self) {
        if let Some(e) = &mut self.editing {
            if let Shape::Text {
                text, size, extent, ..
            } = &mut e.ann.shape
            {
                // Measure with a placeholder so the caret box has height when empty.
                let probe = if text.is_empty() { " " } else { text.as_str() };
                *extent = (self.measure)(probe, *size);
            }
        }
    }

    /// Finish text editing, adding the annotation (or discarding it when empty).
    pub fn commit_text(&mut self) {
        let Some(edit) = self.editing.take() else {
            return;
        };
        let mut ann = edit.ann;
        if let Shape::Text {
            text, size, extent, ..
        } = &mut ann.shape
        {
            *extent = (self.measure)(text, *size);
        }
        let empty = ann.is_degenerate();
        match edit.restore_index {
            Some(idx) => {
                if !empty {
                    let idx = idx.min(self.doc.items.len());
                    self.doc.items.insert(idx, ann);
                }
                self.doc.discard_checkpoint_if_unchanged();
            }
            None => {
                if !empty {
                    self.doc.push(ann);
                }
            }
        }
    }

    pub fn on_char(&mut self, c: char) -> Outcome {
        let Some(edit) = &mut self.editing else {
            return Outcome::Nothing;
        };
        let Shape::Text { text, .. } = &mut edit.ann.shape else {
            return Outcome::Nothing;
        };
        match c {
            '\u{8}' => {
                text.pop();
            }
            '\r' | '\n' => text.push('\n'),
            c if !c.is_control() => text.push(c),
            _ => return Outcome::Nothing,
        }
        self.remeasure_editing();
        Outcome::Redraw
    }

    // ----- mouse -----

    pub fn on_mouse_move(&mut self, p: PointF, mods: Mods) -> Outcome {
        self.cursor = p;
        let prev_hover = self.hover;
        self.hover = if self.drag == Drag::None {
            self.toolbar().and_then(|l| l.hit(p))
        } else {
            None
        };
        let hover_changed = prev_hover != self.hover;
        match self.drag.clone() {
            Drag::None => {
                // Redraw while selecting so the crosshair guides follow the cursor.
                if self.phase == Phase::Selecting || hover_changed {
                    Outcome::Redraw
                } else {
                    Outcome::Nothing
                }
            }
            Drag::NewSelection { .. } => Outcome::Redraw,
            Drag::MoveSelection { start, orig } => {
                let d = (
                    (p.x - start.x).round() as i32,
                    (p.y - start.y).round() as i32,
                );
                self.selection = orig.offset(d.0, d.1).clamp_inside(&self.bounds);
                Outcome::Redraw
            }
            Drag::ResizeSelection { handle, orig } => {
                let r = resize_rect(orig.to_f(), handle, p);
                let r = RectI::new(
                    r.left.round() as i32,
                    r.top.round() as i32,
                    r.right.round() as i32,
                    r.bottom.round() as i32,
                )
                .intersect(&self.bounds);
                if r.width() >= 1 && r.height() >= 1 {
                    self.selection = r;
                }
                Outcome::Redraw
            }
            Drag::Draw { start } => {
                if let Some(d) = &mut self.draft {
                    update_draft(d, start, p, mods.shift);
                }
                Outcome::Redraw
            }
            Drag::MoveAnn { id, last } => {
                let (dx, dy) = (p.x - last.x, p.y - last.y);
                let mut moved = PointF::new(p.x, p.y);
                if let Some(a) = self.doc.get_mut(id) {
                    if a.tool().is_pixel_effect() {
                        // Keep fractional remainder so slow drags still move.
                        let (rx, ry) = (dx.round(), dy.round());
                        a.translate(rx, ry);
                        moved = PointF::new(last.x + rx, last.y + ry);
                    } else {
                        a.translate(dx, dy);
                    }
                }
                self.drag = Drag::MoveAnn { id, last: moved };
                Outcome::Redraw
            }
            Drag::ResizeAnn { id, handle, orig } => {
                let mut q = p;
                if mods.shift {
                    let anchor = handle_opposite(handle).position(&orig);
                    q = constrain_square(anchor, p);
                }
                if let Some(a) = self.doc.get_mut(id) {
                    a.set_box(resize_rect(orig, handle, q));
                }
                Outcome::Redraw
            }
            Drag::MoveEndpoint { id, index } => {
                if let Some(a) = self.doc.get_mut(id) {
                    let q = match (mods.shift, a.endpoints()) {
                        (true, Some((pa, pb))) => constrain_45(if index == 0 { pb } else { pa }, p),
                        _ => p,
                    };
                    a.set_endpoint(index, q);
                }
                Outcome::Redraw
            }
        }
    }

    pub fn on_left_down(&mut self, p: PointF, mods: Mods) -> Outcome {
        self.cursor = p;
        if let Some(e) = &self.editing {
            if e.ann.bounds().inflate(4.0).contains(p) {
                return Outcome::Nothing;
            }
            self.commit_text();
        }
        if let Some(b) = self.toolbar().and_then(|l| l.hit(p)) {
            return self.on_button(b);
        }
        if self.toolbar().is_some_and(|l| l.panel.contains(p)) {
            return Outcome::Nothing;
        }
        if self.phase == Phase::Selecting {
            self.drag = Drag::NewSelection { start: p };
            return Outcome::Redraw;
        }

        // Handles of the selected annotation.
        if let (Some(h), Some(id)) = (self.annotation_handle_at(p), self.selected) {
            self.doc.checkpoint();
            self.drag = match h {
                AnnHandle::Box(handle) => Drag::ResizeAnn {
                    id,
                    handle,
                    orig: self
                        .doc
                        .get(id)
                        .and_then(|a| a.box_rect())
                        .unwrap_or_default(),
                },
                AnnHandle::Endpoint(index) => Drag::MoveEndpoint { id, index },
            };
            return Outcome::Redraw;
        }
        // Selection handles work with every tool.
        if let Some(handle) = hit_handle(&self.selection.to_f(), p, self.handle_radius()) {
            self.drag = Drag::ResizeSelection {
                handle,
                orig: self.selection,
            };
            return Outcome::Redraw;
        }

        match self.tool {
            Tool::Select => {
                if let Some(id) = self.doc.hit_test(p, self.hit_tolerance()) {
                    self.selected = Some(id);
                    self.doc.checkpoint();
                    self.drag = Drag::MoveAnn { id, last: p };
                } else if self.selection.to_f().contains(p) {
                    self.selected = None;
                    self.drag = Drag::MoveSelection {
                        start: p,
                        orig: self.selection,
                    };
                } else {
                    self.selected = None;
                    self.drag = Drag::NewSelection { start: p };
                }
            }
            Tool::Text => {
                let hit = self
                    .doc
                    .hit_test(p, self.hit_tolerance())
                    .filter(|id| self.doc.get(*id).is_some_and(|a| a.tool() == Tool::Text));
                match hit {
                    Some(id) => self.edit_existing_text(id),
                    None => self.begin_text(p),
                }
            }
            tool => {
                let id = self.doc.allocate_id();
                let pref = self.pref(tool);
                let mut ann = new_annotation(id, tool, p, pref);
                update_draft(&mut ann, p, p, mods.shift);
                self.draft = Some(ann);
                self.drag = Drag::Draw { start: p };
            }
        }
        Outcome::Redraw
    }

    pub fn on_left_up(&mut self, p: PointF, mods: Mods) -> Outcome {
        self.on_mouse_move(p, mods);
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        match drag {
            Drag::None => return Outcome::Nothing,
            Drag::NewSelection { start } => {
                let r = self.rect_between(start, p);
                if r.width() >= 3 && r.height() >= 3 {
                    self.selection = r;
                    self.phase = Phase::Annotating;
                } else if self.phase == Phase::Selecting {
                    // A click without dragging selects the whole monitor.
                    self.selection = self.monitor_at(p).rect.intersect(&self.bounds);
                    self.phase = Phase::Annotating;
                }
            }
            Drag::Draw { .. } => {
                if let Some(a) = self.draft.take() {
                    if !a.is_degenerate() {
                        self.doc.push(a);
                    }
                }
            }
            Drag::MoveAnn { .. } | Drag::ResizeAnn { .. } | Drag::MoveEndpoint { .. } => {
                self.doc.discard_checkpoint_if_unchanged();
            }
            Drag::MoveSelection { .. } | Drag::ResizeSelection { .. } => {}
        }
        Outcome::Redraw
    }

    pub fn on_double_click(&mut self, p: PointF) -> Outcome {
        if self.phase != Phase::Annotating || self.editing.is_some() {
            return Outcome::Nothing;
        }
        if self.tool == Tool::Select {
            if let Some(id) = self.doc.hit_test(p, self.hit_tolerance()) {
                if self.doc.get(id).is_some_and(|a| a.tool() == Tool::Text) {
                    self.drag = Drag::None;
                    self.doc.discard_checkpoint_if_unchanged();
                    self.edit_existing_text(id);
                    return Outcome::Redraw;
                }
            }
            // Double-click inside the selection copies, like many capture tools.
            if self.selection.to_f().contains(p) && self.doc.hit_test(p, 0.0).is_none() {
                self.drag = Drag::None;
                return Outcome::Command(Command::Copy);
            }
        }
        Outcome::Nothing
    }

    /// Right click: abort the current drag, otherwise start the selection over,
    /// otherwise exit.
    pub fn on_right_down(&mut self) -> Outcome {
        if self.editing.is_some() {
            self.commit_text();
            return Outcome::Redraw;
        }
        if self.cancel_drag() {
            return Outcome::Redraw;
        }
        match self.phase {
            Phase::Selecting => Outcome::Command(Command::Cancel),
            Phase::Annotating => {
                self.phase = Phase::Selecting;
                self.selected = None;
                Outcome::Redraw
            }
        }
    }

    fn cancel_drag(&mut self) -> bool {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::None => false,
            Drag::MoveAnn { .. } | Drag::ResizeAnn { .. } | Drag::MoveEndpoint { .. } => {
                self.doc.rollback_checkpoint();
                true
            }
            Drag::MoveSelection { orig, .. } | Drag::ResizeSelection { orig, .. } => {
                self.selection = orig;
                true
            }
            Drag::Draw { .. } => {
                self.draft = None;
                true
            }
            Drag::NewSelection { .. } => true,
        }
    }

    fn on_button(&mut self, b: Button) -> Outcome {
        match b {
            Button::Tool(t) => self.set_tool(t),
            Button::Undo => self.undo(),
            Button::Redo => self.redo(),
            Button::Copy => Outcome::Command(Command::Copy),
            Button::Save => Outcome::Command(Command::Save),
            Button::Close => Outcome::Command(Command::Cancel),
            Button::Swatch(i) => {
                self.set_color(PALETTE[i]);
                Outcome::Redraw
            }
            Button::SizeDown => {
                self.step_size(-1.0);
                Outcome::Redraw
            }
            Button::SizeUp => {
                self.step_size(1.0);
                Outcome::Redraw
            }
            Button::Fill => {
                self.toggle_fill();
                Outcome::Redraw
            }
        }
    }

    // ----- keyboard -----

    pub fn on_key(&mut self, key: Key, mods: Mods) -> Outcome {
        if self.editing.is_some() {
            // Text input arrives through on_char; only these keys end editing.
            return match key {
                Key::Escape => {
                    self.commit_text();
                    Outcome::Redraw
                }
                Key::Enter if mods.ctrl => {
                    self.commit_text();
                    Outcome::Redraw
                }
                _ => Outcome::Nothing,
            };
        }
        if self.drag != Drag::None {
            if key == Key::Escape {
                self.cancel_drag();
                return Outcome::Redraw;
            }
            return Outcome::Nothing;
        }
        let annotating = self.phase == Phase::Annotating;
        match key {
            Key::Escape => Outcome::Command(Command::Cancel),
            Key::Enter => {
                if !annotating {
                    self.preselect(self.monitor_at(self.cursor).rect);
                }
                Outcome::Command(Command::Copy)
            }
            Key::Char('C') if mods.ctrl && annotating => Outcome::Command(Command::Copy),
            Key::Char('S') if mods.ctrl && annotating => Outcome::Command(Command::Save),
            Key::Char('Z') if mods.ctrl && mods.shift => self.redo(),
            Key::Char('Z') if mods.ctrl => self.undo(),
            Key::Char('Y') if mods.ctrl => self.redo(),
            Key::Char('A') if mods.ctrl => {
                self.preselect(self.monitor_at(self.cursor).rect);
                Outcome::Redraw
            }
            Key::Delete | Key::Back => match self.selected.take() {
                Some(id) => {
                    self.doc.remove(id);
                    Outcome::Redraw
                }
                None => Outcome::Nothing,
            },
            Key::Plus => {
                self.step_size(1.0);
                Outcome::Redraw
            }
            Key::Minus => {
                self.step_size(-1.0);
                Outcome::Redraw
            }
            Key::Left | Key::Right | Key::Up | Key::Down if annotating => {
                let step = if mods.shift { 10 } else { 1 };
                let (dx, dy) = match key {
                    Key::Left => (-step, 0),
                    Key::Right => (step, 0),
                    Key::Up => (0, -step),
                    _ => (0, step),
                };
                if let Some(id) = self.selected {
                    self.doc.modify(id, |a| a.translate(dx as f32, dy as f32));
                } else if mods.ctrl {
                    let s = self.selection;
                    let r = RectI::new(s.left, s.top, s.right + dx, s.bottom + dy);
                    if r.width() >= 1 && r.height() >= 1 {
                        self.selection = r.intersect(&self.bounds);
                    }
                } else {
                    self.selection = self.selection.offset(dx, dy).clamp_inside(&self.bounds);
                }
                Outcome::Redraw
            }
            Key::Char(c) if !mods.ctrl && !mods.alt => {
                if let Some(t) = self.tool_for_key(c) {
                    self.set_tool(t)
                } else if c == 'F' {
                    self.toggle_fill();
                    Outcome::Redraw
                } else {
                    Outcome::Nothing
                }
            }
            _ => Outcome::Nothing,
        }
    }

    fn tool_for_key(&self, c: char) -> Option<Tool> {
        self.tool_keys
            .iter()
            .find(|(_, k)| **k == c)
            .map(|(t, _)| *t)
    }

    pub fn key_for(&self, t: Tool) -> char {
        self.tool_keys.get(&t).copied().unwrap_or(t.default_key())
    }

    // ----- annotation handles -----

    fn annotation_handle_at(&self, p: PointF) -> Option<AnnHandle> {
        if self.tool != Tool::Select {
            return None;
        }
        let a = self.selected_annotation()?;
        let radius = self.handle_radius();
        match a.resize_kind() {
            ResizeKind::Box => hit_handle(&a.box_rect()?, p, radius).map(AnnHandle::Box),
            ResizeKind::Endpoints => {
                let (pa, pb) = a.endpoints()?;
                if pa.distance(p) <= radius {
                    Some(AnnHandle::Endpoint(0))
                } else if pb.distance(p) <= radius {
                    Some(AnnHandle::Endpoint(1))
                } else {
                    None
                }
            }
            ResizeKind::None => None,
        }
    }

    /// Selection handle size for the renderer.
    pub fn ui_scale(&self) -> f32 {
        if self.phase == Phase::Annotating {
            self.selection_scale()
        } else {
            self.scale_at(self.cursor)
        }
    }
}

enum AnnHandle {
    Box(Handle),
    Endpoint(usize),
}

fn handle_cursor(h: Handle) -> CursorKind {
    if h.is_diagonal_main() {
        CursorKind::SizeNwse
    } else if h.is_diagonal_anti() {
        CursorKind::SizeNesw
    } else if h.is_horizontal() {
        CursorKind::SizeWe
    } else {
        CursorKind::SizeNs
    }
}

fn handle_opposite(h: Handle) -> Handle {
    match h {
        Handle::TopLeft => Handle::BottomRight,
        Handle::Top => Handle::Bottom,
        Handle::TopRight => Handle::BottomLeft,
        Handle::Right => Handle::Left,
        Handle::BottomRight => Handle::TopLeft,
        Handle::Bottom => Handle::Top,
        Handle::BottomLeft => Handle::TopRight,
        Handle::Left => Handle::Right,
    }
}

fn new_annotation(id: u64, tool: Tool, p: PointF, pref: ToolPrefs) -> Annotation {
    let r = RectF::from_points(p, p);
    let ri = RectI::new(p.x as i32, p.y as i32, p.x as i32, p.y as i32);
    let shape = match tool {
        Tool::Pen => Shape::Pen { points: vec![p] },
        Tool::Highlighter => Shape::Highlighter { points: vec![p] },
        Tool::Line => Shape::Line { a: p, b: p },
        Tool::Arrow => Shape::Arrow { a: p, b: p },
        Tool::Rect => Shape::Rect {
            r,
            filled: pref.filled,
        },
        Tool::Ellipse => Shape::Ellipse {
            r,
            filled: pref.filled,
        },
        Tool::Blur => Shape::Blur {
            r: ri,
            radius: pref.size as u32,
        },
        Tool::Pixelate => Shape::Pixelate {
            r: ri,
            block: pref.size as u32,
        },
        Tool::Redact => Shape::Redact { r: ri },
        Tool::Select | Tool::Text => unreachable!("not a drawing tool"),
    };
    let width = match tool {
        Tool::Blur | Tool::Pixelate | Tool::Redact => 1.0,
        _ => pref.size,
    };
    Annotation {
        id,
        shape,
        color: pref.color,
        width,
    }
}

fn update_draft(a: &mut Annotation, start: PointF, p: PointF, shift: bool) {
    match &mut a.shape {
        Shape::Pen { points } | Shape::Highlighter { points } => {
            if shift && !points.is_empty() {
                // Shift draws a straight segment from the stroke start.
                let first = points[0];
                points.truncate(1);
                points.push(constrain_45(first, p));
            } else if points.last().is_none_or(|l| l.distance(p) >= 1.0) {
                points.push(p);
            }
        }
        Shape::Line { b, .. } | Shape::Arrow { b, .. } => {
            *b = if shift { constrain_45(start, p) } else { p };
        }
        Shape::Rect { .. }
        | Shape::Ellipse { .. }
        | Shape::Blur { .. }
        | Shape::Pixelate { .. }
        | Shape::Redact { .. } => {
            let q = if shift { constrain_square(start, p) } else { p };
            a.set_box(RectF::from_points(start, q));
        }
        Shape::Text { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        let prefs = Tool::ALL
            .iter()
            .map(|t| {
                (
                    *t,
                    ToolPrefs {
                        color: PALETTE[0],
                        size: if *t == Tool::Blur { 10.0 } else { 4.0 },
                        filled: false,
                    },
                )
            })
            .collect();
        let keys = Tool::ALL.iter().map(|t| (*t, t.default_key())).collect();
        Session::new(
            RectI::new(0, 0, 3840, 1080),
            vec![
                Monitor {
                    rect: RectI::new(0, 0, 1920, 1080),
                    dpi: 96,
                },
                Monitor {
                    rect: RectI::new(1920, 0, 3840, 1080),
                    dpi: 144,
                },
            ],
            Tool::Rect,
            prefs,
            keys,
            Box::new(|t, s| (t.chars().count() as f32 * s * 0.5, s * 1.2)),
        )
    }

    const M: Mods = Mods {
        shift: false,
        ctrl: false,
        alt: false,
    };

    fn drag(s: &mut Session, a: (f32, f32), b: (f32, f32)) {
        s.on_left_down(PointF::new(a.0, a.1), M);
        s.on_mouse_move(PointF::new((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), M);
        s.on_left_up(PointF::new(b.0, b.1), M);
    }

    fn selected_session() -> Session {
        let mut s = session();
        drag(&mut s, (100.0, 100.0), (600.0, 400.0));
        s
    }

    #[test]
    fn drag_selects_region() {
        let s = selected_session();
        assert_eq!(s.phase, Phase::Annotating);
        assert_eq!(s.selection, RectI::new(100, 100, 600, 400));
    }

    #[test]
    fn reverse_drag_normalizes() {
        let mut s = session();
        drag(&mut s, (600.0, 400.0), (100.0, 100.0));
        assert_eq!(s.selection, RectI::new(100, 100, 600, 400));
    }

    #[test]
    fn click_selects_monitor() {
        let mut s = session();
        s.on_left_down(PointF::new(2000.0, 50.0), M);
        s.on_left_up(PointF::new(2000.0, 50.0), M);
        assert_eq!(s.selection, RectI::new(1920, 0, 3840, 1080));
    }

    #[test]
    fn selection_spanning_monitors() {
        let mut s = session();
        drag(&mut s, (1800.0, 10.0), (2100.0, 200.0));
        assert_eq!(s.selection, RectI::new(1800, 10, 2100, 200));
    }

    #[test]
    fn draw_blur_and_undo() {
        let mut s = selected_session();
        s.on_key(Key::Char('B'), M);
        assert_eq!(s.tool, Tool::Blur);
        drag(&mut s, (150.0, 150.0), (250.0, 200.0));
        assert_eq!(s.doc.items.len(), 1);
        assert_eq!(
            s.doc.items[0].shape,
            Shape::Blur {
                r: RectI::new(150, 150, 250, 200),
                radius: 10
            }
        );
        s.on_key(Key::Char('Z'), Mods { ctrl: true, ..M });
        assert!(s.doc.items.is_empty());
        s.on_key(Key::Char('Y'), Mods { ctrl: true, ..M });
        assert_eq!(s.doc.items.len(), 1);
    }

    #[test]
    fn tiny_drag_creates_nothing() {
        let mut s = selected_session();
        s.on_key(Key::Char('K'), M);
        drag(&mut s, (150.0, 150.0), (151.0, 150.0));
        assert!(s.doc.items.is_empty());
    }

    #[test]
    fn selection_move_keeps_annotations_in_place() {
        let mut s = selected_session();
        drag(&mut s, (150.0, 150.0), (250.0, 250.0));
        let before = s.doc.items.clone();
        s.on_key(Key::Char('V'), M);
        drag(&mut s, (500.0, 300.0), (550.0, 320.0));
        assert_eq!(s.selection, RectI::new(150, 120, 650, 420));
        assert_eq!(
            s.doc.items, before,
            "annotations are anchored to image content"
        );
    }

    #[test]
    fn arrow_keys_move_and_resize_selection() {
        let mut s = selected_session();
        s.on_key(Key::Right, M);
        s.on_key(Key::Down, Mods { shift: true, ..M });
        assert_eq!(s.selection, RectI::new(101, 110, 601, 410));
        s.on_key(Key::Left, Mods { ctrl: true, ..M });
        assert_eq!(s.selection.width(), 499);
    }

    #[test]
    fn selection_clamped_to_desktop() {
        let mut s = selected_session();
        for _ in 0..20 {
            s.on_key(Key::Up, Mods { shift: true, ..M });
        }
        assert_eq!(s.selection.top, 0);
        assert_eq!(s.selection.height(), 300);
    }

    #[test]
    fn select_move_and_delete_annotation() {
        let mut s = selected_session();
        s.on_key(Key::Char('K'), M);
        drag(&mut s, (150.0, 150.0), (250.0, 250.0));
        s.on_key(Key::Char('V'), M);
        drag(&mut s, (200.0, 200.0), (210.0, 220.0));
        assert_eq!(
            s.doc.items[0].shape,
            Shape::Redact {
                r: RectI::new(160, 170, 260, 270)
            }
        );
        assert!(s.selected.is_some());
        s.on_key(Key::Delete, M);
        assert!(s.doc.items.is_empty());
        s.undo();
        assert_eq!(s.doc.items.len(), 1);
        s.undo();
        assert_eq!(
            s.doc.items[0].shape,
            Shape::Redact {
                r: RectI::new(150, 150, 250, 250)
            }
        );
    }

    #[test]
    fn resize_annotation_with_handle() {
        let mut s = selected_session();
        s.on_key(Key::Char('X'), M);
        drag(&mut s, (150.0, 150.0), (250.0, 250.0));
        s.on_key(Key::Char('V'), M);
        // select it
        s.on_left_down(PointF::new(200.0, 200.0), M);
        s.on_left_up(PointF::new(200.0, 200.0), M);
        // drag bottom-right handle
        drag(&mut s, (250.0, 250.0), (300.0, 280.0));
        assert_eq!(
            s.doc.items[0].box_rect(),
            Some(RectF::new(150.0, 150.0, 300.0, 280.0))
        );
    }

    #[test]
    fn escape_cancels_drag_then_session() {
        let mut s = selected_session();
        s.on_left_down(PointF::new(150.0, 150.0), M);
        s.on_mouse_move(PointF::new(300.0, 300.0), M);
        assert_eq!(s.on_key(Key::Escape, M), Outcome::Redraw);
        assert!(s.doc.items.is_empty());
        assert_eq!(s.on_key(Key::Escape, M), Outcome::Command(Command::Cancel));
    }

    #[test]
    fn text_editing_does_not_trigger_shortcuts() {
        let mut s = selected_session();
        s.on_key(Key::Char('T'), M);
        s.on_left_down(PointF::new(200.0, 200.0), M);
        s.on_left_up(PointF::new(200.0, 200.0), M);
        assert!(s.editing.is_some());
        for c in "Bike".chars() {
            assert_eq!(
                s.on_key(Key::Char(c.to_ascii_uppercase()), M),
                Outcome::Nothing
            );
            s.on_char(c);
        }
        assert_eq!(s.tool, Tool::Text);
        assert_eq!(s.on_key(Key::Escape, M), Outcome::Redraw);
        match &s.doc.items[0].shape {
            Shape::Text { text, .. } => assert_eq!(text, "Bike"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn empty_text_is_discarded() {
        let mut s = selected_session();
        s.on_key(Key::Char('T'), M);
        s.on_left_down(PointF::new(200.0, 200.0), M);
        s.on_key(Key::Escape, M);
        assert!(s.doc.items.is_empty());
        assert!(!s.doc.can_undo());
    }

    #[test]
    fn edit_existing_text_preserves_layer_and_undo() {
        let mut s = selected_session();
        s.on_key(Key::Char('T'), M);
        s.on_left_down(PointF::new(200.0, 200.0), M);
        s.on_char('a');
        s.on_key(Key::Escape, M);
        s.on_key(Key::Char('K'), M);
        drag(&mut s, (400.0, 300.0), (450.0, 350.0));
        s.on_key(Key::Char('T'), M);
        s.on_left_down(PointF::new(202.0, 205.0), M);
        assert!(s.editing.is_some());
        s.on_char('b');
        s.commit_text();
        assert_eq!(s.doc.items.len(), 2);
        assert!(matches!(&s.doc.items[0].shape, Shape::Text { text, .. } if text == "ab"));
        s.undo();
        assert!(matches!(&s.doc.items[0].shape, Shape::Text { text, .. } if text == "a"));
    }

    #[test]
    fn size_and_color_apply_to_tool_and_selection() {
        let mut s = selected_session();
        s.on_key(Key::Plus, M);
        assert_eq!(s.pref(Tool::Rect).size, 5.0);
        drag(&mut s, (150.0, 150.0), (250.0, 250.0));
        assert_eq!(s.doc.items[0].width, 5.0);
        s.on_key(Key::Char('V'), M);
        s.on_left_down(PointF::new(150.0, 200.0), M);
        s.on_left_up(PointF::new(150.0, 200.0), M);
        assert!(s.selected.is_some());
        s.on_key(Key::Minus, M);
        s.on_key(Key::Minus, M);
        assert_eq!(s.doc.items[0].width, 3.0);
        s.set_color(PALETTE[4]);
        assert_eq!(s.doc.items[0].color, PALETTE[4]);
        assert_eq!(s.pref(Tool::Rect).color, PALETTE[0]);
    }

    #[test]
    fn size_is_clamped() {
        let mut s = selected_session();
        s.on_key(Key::Char('B'), M);
        for _ in 0..100 {
            s.on_key(Key::Plus, M);
        }
        assert_eq!(s.pref(Tool::Blur).size, Tool::Blur.size_range().1);
    }

    #[test]
    fn shift_constrains_rectangle_to_square() {
        let mut s = selected_session();
        let sh = Mods { shift: true, ..M };
        s.on_left_down(PointF::new(150.0, 150.0), sh);
        s.on_mouse_move(PointF::new(250.0, 190.0), sh);
        s.on_left_up(PointF::new(250.0, 190.0), sh);
        let r = s.doc.items[0].box_rect().unwrap();
        assert_eq!(r.width(), r.height());
    }

    #[test]
    fn right_click_restarts_then_cancels() {
        let mut s = selected_session();
        drag(&mut s, (150.0, 150.0), (250.0, 250.0));
        assert_eq!(s.on_right_down(), Outcome::Redraw);
        assert_eq!(s.phase, Phase::Selecting);
        assert_eq!(s.doc.items.len(), 1, "annotations survive reselection");
        assert_eq!(s.on_right_down(), Outcome::Command(Command::Cancel));
    }

    #[test]
    fn toolbar_scale_follows_monitor_dpi() {
        let mut s = session();
        drag(&mut s, (2000.0, 100.0), (2400.0, 300.0));
        let l = s.toolbar().unwrap();
        assert_eq!(l.scale, 1.5);
        assert!(l.panel.left >= 1920.0);
    }

    #[test]
    fn toolbar_button_switches_tool() {
        let mut s = selected_session();
        let l = s.toolbar().unwrap();
        let r = l.rect_of(Button::Tool(Tool::Pixelate)).unwrap();
        s.on_left_down(PointF::new(r.left + 3.0, r.top + 3.0), M);
        assert_eq!(s.tool, Tool::Pixelate);
        assert!(s.doc.items.is_empty());
    }

    #[test]
    fn enter_and_ctrl_c_copy() {
        let mut s = selected_session();
        assert_eq!(s.on_key(Key::Enter, M), Outcome::Command(Command::Copy));
        assert_eq!(
            s.on_key(Key::Char('C'), Mods { ctrl: true, ..M }),
            Outcome::Command(Command::Copy)
        );
        assert_eq!(
            s.on_key(Key::Char('S'), Mods { ctrl: true, ..M }),
            Outcome::Command(Command::Save)
        );
    }
}
