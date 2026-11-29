//! Platform-independent geometry.
//!
//! Coordinate system: every coordinate used by a capture session is expressed in
//! *image space*: physical pixels relative to the top-left corner of the captured
//! virtual desktop. The overlay window is placed exactly over the virtual desktop
//! with the same physical size, so overlay client coordinates equal image space.
//! Virtual-desktop coordinates (which may be negative) are converted once, at
//! capture time, by subtracting the virtual desktop origin.

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

impl PointF {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    pub fn offset(self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy)
    }
    pub fn distance(self, o: PointF) -> f32 {
        ((self.x - o.x).powi(2) + (self.y - o.y).powi(2)).sqrt()
    }
}

/// Integer rectangle, half-open: `[left, right) x [top, bottom)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
    pub fn from_xywh(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self::new(x, y, x + w, y + h)
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }
    pub fn normalized(self) -> Self {
        Self::new(
            self.left.min(self.right),
            self.top.min(self.bottom),
            self.left.max(self.right),
            self.top.max(self.bottom),
        )
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    pub fn intersect(&self, o: &RectI) -> RectI {
        let r = RectI::new(
            self.left.max(o.left),
            self.top.max(o.top),
            self.right.min(o.right),
            self.bottom.min(o.bottom),
        );
        if r.is_empty() {
            RectI::default()
        } else {
            r
        }
    }
    pub fn union(&self, o: &RectI) -> RectI {
        RectI::new(
            self.left.min(o.left),
            self.top.min(o.top),
            self.right.max(o.right),
            self.bottom.max(o.bottom),
        )
    }
    pub fn offset(self, dx: i32, dy: i32) -> Self {
        Self::new(
            self.left + dx,
            self.top + dy,
            self.right + dx,
            self.bottom + dy,
        )
    }
    /// Translate so the rectangle lies inside `bounds` (keeping its size when possible).
    pub fn clamp_inside(self, bounds: &RectI) -> Self {
        let w = self.width().min(bounds.width());
        let h = self.height().min(bounds.height());
        let x = self.left.clamp(bounds.left, bounds.right - w);
        let y = self.top.clamp(bounds.top, bounds.bottom - h);
        RectI::from_xywh(x, y, w, h)
    }
    pub fn to_f(self) -> RectF {
        RectF::new(
            self.left as f32,
            self.top as f32,
            self.right as f32,
            self.bottom as f32,
        )
    }
    pub fn center(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub const fn new(left: f32, top: f32, right: f32, bottom: f32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
    pub fn from_points(a: PointF, b: PointF) -> Self {
        Self::new(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
    }
    pub fn width(&self) -> f32 {
        self.right - self.left
    }
    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }
    pub fn normalized(self) -> Self {
        Self::from_points(
            PointF::new(self.left, self.top),
            PointF::new(self.right, self.bottom),
        )
    }
    pub fn contains(&self, p: PointF) -> bool {
        p.x >= self.left && p.x <= self.right && p.y >= self.top && p.y <= self.bottom
    }
    pub fn inflate(self, d: f32) -> Self {
        Self::new(self.left - d, self.top - d, self.right + d, self.bottom + d)
    }
    pub fn offset(self, dx: f32, dy: f32) -> Self {
        Self::new(
            self.left + dx,
            self.top + dy,
            self.right + dx,
            self.bottom + dy,
        )
    }
    /// Snap outward to whole pixels. Used for pixel effects so that redaction
    /// never leaves partially covered (anti-aliased) edge pixels.
    pub fn snap_out(self) -> RectI {
        RectI::new(
            self.left.floor() as i32,
            self.top.floor() as i32,
            self.right.ceil() as i32,
            self.bottom.ceil() as i32,
        )
    }
    pub fn union(&self, o: &RectF) -> RectF {
        RectF::new(
            self.left.min(o.left),
            self.top.min(o.top),
            self.right.max(o.right),
            self.bottom.max(o.bottom),
        )
    }
    pub fn from_points_iter(mut pts: impl Iterator<Item = PointF>) -> RectF {
        let Some(first) = pts.next() else {
            return RectF::default();
        };
        pts.fold(RectF::from_points(first, first), |r, p| {
            RectF::new(
                r.left.min(p.x),
                r.top.min(p.y),
                r.right.max(p.x),
                r.bottom.max(p.y),
            )
        })
    }
}

/// The eight resize handles of a rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
}

impl Handle {
    pub const ALL: [Handle; 8] = [
        Handle::TopLeft,
        Handle::Top,
        Handle::TopRight,
        Handle::Right,
        Handle::BottomRight,
        Handle::Bottom,
        Handle::BottomLeft,
        Handle::Left,
    ];

    pub fn position(self, r: &RectF) -> PointF {
        let cx = (r.left + r.right) / 2.0;
        let cy = (r.top + r.bottom) / 2.0;
        match self {
            Handle::TopLeft => PointF::new(r.left, r.top),
            Handle::Top => PointF::new(cx, r.top),
            Handle::TopRight => PointF::new(r.right, r.top),
            Handle::Right => PointF::new(r.right, cy),
            Handle::BottomRight => PointF::new(r.right, r.bottom),
            Handle::Bottom => PointF::new(cx, r.bottom),
            Handle::BottomLeft => PointF::new(r.left, r.bottom),
            Handle::Left => PointF::new(r.left, cy),
        }
    }

    /// True if the handle moves horizontally / diagonally etc. (for cursors).
    pub fn is_diagonal_main(self) -> bool {
        matches!(self, Handle::TopLeft | Handle::BottomRight)
    }
    pub fn is_diagonal_anti(self) -> bool {
        matches!(self, Handle::TopRight | Handle::BottomLeft)
    }
    pub fn is_horizontal(self) -> bool {
        matches!(self, Handle::Left | Handle::Right)
    }
}

/// Find a handle within `radius` of `p`. Corners win over edges.
pub fn hit_handle(r: &RectF, p: PointF, radius: f32) -> Option<Handle> {
    let mut best: Option<(Handle, f32)> = None;
    for h in Handle::ALL {
        let d = h.position(r).distance(p);
        if d <= radius && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((h, d));
        }
    }
    best.map(|(h, _)| h)
}

/// Resize `start` by dragging `handle` to `p`. Dragging past the opposite edge
/// flips the rectangle; the result is always normalised.
pub fn resize_rect(start: RectF, handle: Handle, p: PointF) -> RectF {
    let mut r = start;
    match handle {
        Handle::TopLeft => {
            r.left = p.x;
            r.top = p.y;
        }
        Handle::Top => r.top = p.y,
        Handle::TopRight => {
            r.right = p.x;
            r.top = p.y;
        }
        Handle::Right => r.right = p.x,
        Handle::BottomRight => {
            r.right = p.x;
            r.bottom = p.y;
        }
        Handle::Bottom => r.bottom = p.y,
        Handle::BottomLeft => {
            r.left = p.x;
            r.bottom = p.y;
        }
        Handle::Left => r.left = p.x,
    }
    r.normalized()
}

/// Snap `b` so the segment `a`->`b` is a multiple of 45 degrees.
pub fn constrain_45(a: PointF, b: PointF) -> PointF {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len == 0.0 {
        return b;
    }
    let step = std::f32::consts::FRAC_PI_4;
    let angle = (dy.atan2(dx) / step).round() * step;
    PointF::new(a.x + len * angle.cos(), a.y + len * angle.sin())
}

/// Snap `b` so the rectangle spanned by `a` and `b` is a square.
pub fn constrain_square(a: PointF, b: PointF) -> PointF {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let side = dx.abs().max(dy.abs());
    PointF::new(a.x + side * sign(dx), a.y + side * sign(dy))
}

fn sign(v: f32) -> f32 {
    if v < 0.0 {
        -1.0
    } else {
        1.0
    }
}

pub fn dist_point_segment(p: PointF, a: PointF, b: PointF) -> f32 {
    let vx = b.x - a.x;
    let vy = b.y - a.y;
    let len2 = vx * vx + vy * vy;
    if len2 == 0.0 {
        return p.distance(a);
    }
    let t = (((p.x - a.x) * vx + (p.y - a.y) * vy) / len2).clamp(0.0, 1.0);
    p.distance(PointF::new(a.x + t * vx, a.y + t * vy))
}

/// Convert a rectangle in virtual-desktop coordinates (may be negative) into
/// image space given the virtual desktop origin.
pub fn virtual_to_image(r: RectI, origin_x: i32, origin_y: i32) -> RectI {
    r.offset(-origin_x, -origin_y)
}

/// Convert logical (DIP) UI lengths to physical pixels for a given DPI.
pub fn dip_to_px(dip: f32, dpi: u32) -> f32 {
    dip * dpi as f32 / 96.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_size() {
        let r = RectI::new(10, 20, 0, 5).normalized();
        assert_eq!(r, RectI::new(0, 5, 10, 20));
        assert_eq!((r.width(), r.height()), (10, 15));
    }

    #[test]
    fn negative_virtual_desktop_coordinates() {
        // Monitor to the left of and above the primary: virtual origin (-1920, -300).
        let sel = RectI::new(-1900, -250, -1000, 100);
        let img = virtual_to_image(sel, -1920, -300);
        assert_eq!(img, RectI::new(20, 50, 920, 400));
    }

    #[test]
    fn intersect_and_union() {
        let a = RectI::new(0, 0, 10, 10);
        let b = RectI::new(5, 5, 20, 20);
        assert_eq!(a.intersect(&b), RectI::new(5, 5, 10, 10));
        assert_eq!(a.union(&b), RectI::new(0, 0, 20, 20));
        assert!(a.intersect(&RectI::new(30, 30, 40, 40)).is_empty());
    }

    #[test]
    fn clamp_inside_keeps_size() {
        let b = RectI::new(0, 0, 100, 100);
        let r = RectI::from_xywh(90, -5, 20, 20).clamp_inside(&b);
        assert_eq!(r, RectI::new(80, 0, 100, 20));
    }

    #[test]
    fn handle_hit_prefers_nearest() {
        let r = RectF::new(0.0, 0.0, 100.0, 50.0);
        assert_eq!(
            hit_handle(&r, PointF::new(1.0, 1.0), 6.0),
            Some(Handle::TopLeft)
        );
        assert_eq!(
            hit_handle(&r, PointF::new(50.0, 49.0), 6.0),
            Some(Handle::Bottom)
        );
        assert_eq!(hit_handle(&r, PointF::new(50.0, 25.0), 6.0), None);
    }

    #[test]
    fn resize_flips_past_opposite_edge() {
        let r = RectF::new(10.0, 10.0, 50.0, 50.0);
        let out = resize_rect(r, Handle::Right, PointF::new(0.0, 30.0));
        assert_eq!(out, RectF::new(0.0, 10.0, 10.0, 50.0));
        let out = resize_rect(r, Handle::TopLeft, PointF::new(20.0, 5.0));
        assert_eq!(out, RectF::new(20.0, 5.0, 50.0, 50.0));
    }

    #[test]
    fn constrain_angles() {
        let b = constrain_45(PointF::new(0.0, 0.0), PointF::new(100.0, 3.0));
        assert!((b.y).abs() < 1e-3 && (b.x - 100.045).abs() < 0.1);
        let b = constrain_45(PointF::new(0.0, 0.0), PointF::new(50.0, 48.0));
        assert!((b.x - b.y).abs() < 1e-3);
        let s = constrain_square(PointF::new(0.0, 0.0), PointF::new(-30.0, 10.0));
        assert_eq!(s, PointF::new(-30.0, 30.0));
    }

    #[test]
    fn segment_distance() {
        let d = dist_point_segment(
            PointF::new(5.0, 5.0),
            PointF::new(0.0, 0.0),
            PointF::new(10.0, 0.0),
        );
        assert!((d - 5.0).abs() < 1e-5);
        let d = dist_point_segment(
            PointF::new(-3.0, 4.0),
            PointF::new(0.0, 0.0),
            PointF::new(10.0, 0.0),
        );
        assert!((d - 5.0).abs() < 1e-5);
    }

    #[test]
    fn snap_out_covers_fractional() {
        let r = RectF::new(1.2, 2.7, 10.1, 10.0).snap_out();
        assert_eq!(r, RectI::new(1, 2, 11, 10));
    }

    #[test]
    fn dpi_scaling() {
        assert_eq!(dip_to_px(10.0, 96), 10.0);
        assert_eq!(dip_to_px(10.0, 120), 12.5);
        assert_eq!(dip_to_px(10.0, 144), 15.0);
        assert_eq!(dip_to_px(10.0, 192), 20.0);
    }
}
