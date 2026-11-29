//! Annotation document with undo/redo.
//!
//! History stores snapshots of the annotation *list* (vector objects, typically a
//! few hundred bytes each), never pixel data. The screenshot itself is immutable
//! for the whole session, so undo never needs image copies.

use super::model::Annotation;

const HISTORY_LIMIT: usize = 256;

#[derive(Default, Debug)]
pub struct Document {
    pub items: Vec<Annotation>,
    undo: Vec<Vec<Annotation>>,
    redo: Vec<Vec<Annotation>>,
    next_id: u64,
}

impl Document {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            ..Default::default()
        }
    }

    pub fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Snapshot the current state before a mutation.
    pub fn checkpoint(&mut self) {
        self.undo.push(self.items.clone());
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Drop the last checkpoint if the mutation turned out to change nothing
    /// (e.g. a click on an annotation without dragging it).
    pub fn discard_checkpoint_if_unchanged(&mut self) {
        if self.undo.last() == Some(&self.items) {
            self.undo.pop();
        }
    }

    /// Abort an in-progress mutation: restore the last checkpoint without
    /// creating a redo entry.
    pub fn rollback_checkpoint(&mut self) {
        if let Some(prev) = self.undo.pop() {
            self.items = prev;
        }
    }

    pub fn push(&mut self, a: Annotation) {
        self.checkpoint();
        self.items.push(a);
    }

    pub fn remove(&mut self, id: u64) -> bool {
        if let Some(i) = self.index_of(id) {
            self.checkpoint();
            self.items.remove(i);
            true
        } else {
            false
        }
    }

    pub fn get(&self, id: u64) -> Option<&Annotation> {
        self.items.iter().find(|a| a.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Annotation> {
        self.items.iter_mut().find(|a| a.id == id)
    }

    /// Modify an annotation as a single undoable step.
    pub fn modify(&mut self, id: u64, f: impl FnOnce(&mut Annotation)) -> bool {
        if self.index_of(id).is_none() {
            return false;
        }
        self.checkpoint();
        if let Some(a) = self.get_mut(id) {
            f(a);
        }
        self.discard_checkpoint_if_unchanged();
        true
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.items.iter().position(|a| a.id == id)
    }

    /// Topmost annotation under the point.
    pub fn hit_test(&self, p: crate::geometry::PointF, tol: f32) -> Option<u64> {
        self.items
            .iter()
            .rev()
            .find(|a| a.hit_test(p, tol))
            .map(|a| a.id)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(prev) => {
                self.redo.push(std::mem::replace(&mut self.items, prev));
                true
            }
            None => false,
        }
    }

    pub fn redo(&mut self) -> bool {
        match self.redo.pop() {
            Some(next) => {
                self.undo.push(std::mem::replace(&mut self.items, next));
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotation::model::{Color, Shape};
    use crate::geometry::{PointF, RectI};

    fn redact(doc: &mut Document) -> Annotation {
        Annotation {
            id: doc.allocate_id(),
            shape: Shape::Redact {
                r: RectI::new(0, 0, 10, 10),
            },
            color: Color::BLACK,
            width: 1.0,
        }
    }

    #[test]
    fn undo_redo_sequence() {
        let mut d = Document::new();
        let a = redact(&mut d);
        let b = redact(&mut d);
        d.push(a.clone());
        d.push(b.clone());
        assert_eq!(d.items.len(), 2);
        assert!(d.undo());
        assert_eq!(d.items, vec![a.clone()]);
        assert!(d.undo());
        assert!(d.items.is_empty());
        assert!(!d.undo());
        assert!(d.redo());
        assert!(d.redo());
        assert_eq!(d.items.len(), 2);
        assert!(!d.redo());
    }

    #[test]
    fn new_action_clears_redo() {
        let mut d = Document::new();
        let a = redact(&mut d);
        d.push(a);
        d.undo();
        assert!(d.can_redo());
        let b = redact(&mut d);
        d.push(b);
        assert!(!d.can_redo());
    }

    #[test]
    fn modify_and_remove_are_undoable() {
        let mut d = Document::new();
        let a = redact(&mut d);
        let id = a.id;
        d.push(a);
        d.modify(id, |x| x.translate(5.0, 5.0));
        assert_eq!(
            d.get(id).unwrap().shape,
            Shape::Redact {
                r: RectI::new(5, 5, 15, 15)
            }
        );
        d.remove(id);
        assert!(d.get(id).is_none());
        d.undo();
        d.undo();
        assert_eq!(
            d.get(id).unwrap().shape,
            Shape::Redact {
                r: RectI::new(0, 0, 10, 10)
            }
        );
    }

    #[test]
    fn noop_modify_leaves_no_history() {
        let mut d = Document::new();
        let a = redact(&mut d);
        let id = a.id;
        d.push(a);
        d.modify(id, |_| {});
        assert!(d.undo());
        assert!(!d.can_undo());
    }

    #[test]
    fn hit_test_returns_topmost() {
        let mut d = Document::new();
        let a = redact(&mut d);
        let b = redact(&mut d);
        let top = b.id;
        d.push(a);
        d.push(b);
        assert_eq!(d.hit_test(PointF::new(5.0, 5.0), 0.0), Some(top));
        assert_eq!(d.hit_test(PointF::new(50.0, 5.0), 0.0), None);
    }
}
