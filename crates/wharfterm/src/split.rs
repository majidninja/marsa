//! Split panes without the toolkit: a tab's area divided into a tree of
//! side-by-side and stacked splits, with one focused leaf.
//!
//! Leaves are addressed by their position in reading order (left to right,
//! top to bottom within each split), which is also the order of `rects`.

/// How a split divides its area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    /// Side by side: a vertical divider.
    Horizontal,
    /// One above the other: a horizontal divider.
    Vertical,
}

/// A direction to move the focus in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// A rectangle in the toolkit's units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The smallest and largest share of a split either side may have.
const MIN_RATIO: f32 = 0.1;
const MAX_RATIO: f32 = 0.9;

#[derive(Debug)]
enum Node<T> {
    Leaf(T),
    Split { axis: Axis, ratio: f32, first: Box<Node<T>>, second: Box<Node<T>> },
}

/// The panes of one tab. Empty after its last leaf is closed.
#[derive(Debug)]
pub struct Layout<T> {
    root: Option<Node<T>>,
    focus: usize,
}

impl<T> Layout<T> {
    /// A layout of one leaf, focused.
    pub fn new(item: T) -> Layout<T> {
        Layout { root: Some(Node::Leaf(item)), focus: 0 }
    }

    /// A layout without a leaf yet.
    pub fn empty() -> Layout<T> {
        Layout { root: None, focus: 0 }
    }

    /// A layout with leaves where they already are: `items` with their
    /// places, which cuts from side to side must be able to part.
    pub fn placed(items: Vec<(T, Rect)>) -> Layout<T> {
        Layout { root: Node::placed(items), focus: 0 }
    }

    pub fn is_empty(&self) -> bool {
        self.root.is_none()
    }

    /// The leaves in reading order.
    pub fn leaves(&self) -> Vec<&T> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.collect(&mut out);
        }
        out
    }

    /// The leaves in reading order, to change.
    pub fn leaves_mut(&mut self) -> Vec<&mut T> {
        let mut out = Vec::new();
        if let Some(root) = &mut self.root {
            root.collect_mut(&mut out);
        }
        out
    }

    pub fn len(&self) -> usize {
        self.leaves().len()
    }

    /// Index of the focused leaf.
    pub fn focus(&self) -> usize {
        self.focus
    }

    /// Focus leaf `index` (ignored when out of range).
    pub fn set_focus(&mut self, index: usize) {
        if index < self.len() {
            self.focus = index;
        }
    }

    pub fn focused(&self) -> Option<&T> {
        self.leaves().get(self.focus).copied()
    }

    pub fn focused_mut(&mut self) -> Option<&mut T> {
        let mut index = self.focus;
        self.root.as_mut()?.leaf_mut(&mut index)
    }

    /// Split the focused leaf along `axis`, half each; `item` goes right of
    /// or below it and takes the focus.
    pub fn split(&mut self, axis: Axis, item: T) {
        let Some(root) = self.root.take() else {
            self.root = Some(Node::Leaf(item));
            self.focus = 0;
            return;
        };
        let mut index = self.focus;
        let mut item = Some(item);
        self.root = Some(root.split_at(&mut index, axis, &mut item));
        self.focus += 1;
    }

    /// Remove leaf `index` and return it; its sibling takes its space. The
    /// focus stays on the same leaf, or moves to the leaf now at the
    /// closed one's place (the one before it at the end).
    pub fn close(&mut self, index: usize) -> Option<T> {
        let root = self.root.take()?;
        let mut at = index;
        let (rest, removed) = root.remove(&mut at);
        self.root = rest;
        if removed.is_some() {
            let len = self.len();
            if index < self.focus || (self.focus == len && self.focus > 0) {
                self.focus -= 1;
            }
        }
        removed
    }

    /// Remove every leaf for which `done` is true, returning them.
    pub fn close_where(&mut self, mut done: impl FnMut(&T) -> bool) -> Vec<T> {
        let mut closed = Vec::new();
        let mut index = 0;
        while index < self.len() {
            if done(self.leaves()[index]) {
                closed.extend(self.close(index));
            } else {
                index += 1;
            }
        }
        closed
    }

    /// The area of every leaf inside `area`, in reading order.
    pub fn rects(&self, area: Rect) -> Vec<Rect> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.rects(area, &mut out);
        }
        out
    }

    /// Move the focus to the nearest leaf in `direction` whose area lies
    /// beside the focused one's. Returns whether it moved.
    pub fn move_focus(&mut self, direction: Direction, area: Rect) -> bool {
        let rects = self.rects(area);
        let Some(&from) = rects.get(self.focus) else { return false };
        let best = rects
            .iter()
            .enumerate()
            .filter_map(|(index, to)| beside(from, *to, direction).map(|gap| (gap, index)))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        match best {
            Some((_, index)) => {
                self.focus = index;
                true
            }
            None => false,
        }
    }

    /// Move the divider of the innermost `axis` split around the focused
    /// leaf by `delta` (a share of that split's size; positive moves it
    /// right or down). Each side keeps at least a tenth.
    pub fn resize(&mut self, axis: Axis, delta: f32) -> bool {
        let mut index = self.focus;
        match &mut self.root {
            Some(root) => root.resize(&mut index, axis, delta).unwrap_or(false),
            None => false,
        }
    }
}

/// A divider between the two sides of a split.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Divider {
    /// The split's axis: a `Horizontal` split has a vertical divider.
    pub axis: Axis,
    /// The split's whole area.
    pub area: Rect,
    /// Where the divider is: an x for `Horizontal`, a y for `Vertical`.
    pub at: f32,
}

impl<T> Layout<T> {
    /// Every divider inside `area`, splits in pre-order (a split before
    /// those inside it); the index is what `drag_divider` takes.
    pub fn dividers(&self, area: Rect) -> Vec<Divider> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            root.dividers(area, &mut out);
        }
        out
    }

    /// Put divider `index` (of `dividers(area)`) at `pos`, an x or y like
    /// `Divider::at`; each side keeps at least a tenth.
    pub fn drag_divider(&mut self, index: usize, pos: f32, area: Rect) {
        let Some(divider) = self.dividers(area).get(index).copied() else { return };
        let (start, size) = match divider.axis {
            Axis::Horizontal => (divider.area.x, divider.area.w),
            Axis::Vertical => (divider.area.y, divider.area.h),
        };
        if size <= 0.0 {
            return;
        }
        let ratio = ((pos - start) / size).clamp(MIN_RATIO, MAX_RATIO);
        let mut index = index;
        if let Some(root) = &mut self.root {
            root.set_ratio(&mut index, ratio);
        }
    }
}

/// If `to` lies in `direction` of `from` and overlaps it across that
/// direction, the distance between their facing edges.
fn beside(from: Rect, to: Rect, direction: Direction) -> Option<f32> {
    const EPS: f32 = 0.5;
    let overlap_x = to.x < from.x + from.w - EPS && from.x < to.x + to.w - EPS;
    let overlap_y = to.y < from.y + from.h - EPS && from.y < to.y + to.h - EPS;
    let gap = match direction {
        Direction::Left if overlap_y => from.x - (to.x + to.w),
        Direction::Right if overlap_y => to.x - (from.x + from.w),
        Direction::Up if overlap_x => from.y - (to.y + to.h),
        Direction::Down if overlap_x => to.y - (from.y + from.h),
        _ => return None,
    };
    (gap > -EPS).then_some(gap.max(0.0))
}

impl<T> Node<T> {
    fn placed(mut items: Vec<(T, Rect)>) -> Option<Node<T>> {
        const EPS: f32 = 1e-4;
        if items.len() < 2 {
            return items.pop().map(|(item, _)| Node::Leaf(item));
        }
        let span = |axis: Axis, r: &Rect| match axis {
            Axis::Horizontal => (r.x, r.x + r.w),
            Axis::Vertical => (r.y, r.y + r.h),
        };
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let spans: Vec<(f32, f32)> = items.iter().map(|(_, r)| span(axis, r)).collect();
            let start = spans.iter().map(|s| s.0).fold(f32::INFINITY, f32::min);
            let end = spans.iter().map(|s| s.1).fold(f32::NEG_INFINITY, f32::max);
            // The first place to cut that goes through no item.
            let cut = spans.iter().map(|s| s.0).filter(|at| {
                *at > start + EPS && spans.iter().all(|s| s.0 >= at - EPS || s.1 <= at + EPS)
            });
            let cut = cut.fold(f32::INFINITY, f32::min);
            if cut.is_finite() {
                let after = |(_, r): &(T, Rect)| span(axis, r).0 >= cut - EPS;
                let (second, first): (Vec<_>, Vec<_>) = items.into_iter().partition(after);
                let ratio = ((cut - start) / (end - start)).clamp(MIN_RATIO, MAX_RATIO);
                let (first, second) = (Node::placed(first)?, Node::placed(second)?);
                let (first, second) = (Box::new(first), Box::new(second));
                return Some(Node::Split { axis, ratio, first, second });
            }
        }
        // They overlap: side by side at least shows them all.
        let last = items.pop().map(|(item, _)| Node::Leaf(item))?;
        let (first, second) = (Box::new(Node::placed(items)?), Box::new(last));
        Some(Node::Split { axis: Axis::Horizontal, ratio: 0.5, first, second })
    }

    fn collect<'a>(&'a self, out: &mut Vec<&'a T>) {
        match self {
            Node::Leaf(item) => out.push(item),
            Node::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }

    fn collect_mut<'a>(&'a mut self, out: &mut Vec<&'a mut T>) {
        match self {
            Node::Leaf(item) => out.push(item),
            Node::Split { first, second, .. } => {
                first.collect_mut(out);
                second.collect_mut(out);
            }
        }
    }

    fn dividers(&self, area: Rect, out: &mut Vec<Divider>) {
        if let Node::Split { axis, ratio, first, second } = self {
            let (a, b) = divide(area, *axis, *ratio);
            let at = match axis {
                Axis::Horizontal => b.x,
                Axis::Vertical => b.y,
            };
            out.push(Divider { axis: *axis, area, at });
            first.dividers(a, out);
            second.dividers(b, out);
        }
    }

    /// Set the ratio of split `*index` in pre-order, counting down.
    fn set_ratio(&mut self, index: &mut usize, value: f32) -> bool {
        let Node::Split { ratio, first, second, .. } = self else { return false };
        if *index == 0 {
            *ratio = value;
            return true;
        }
        *index -= 1;
        first.set_ratio(index, value) || second.set_ratio(index, value)
    }

    fn count(&self) -> usize {
        match self {
            Node::Leaf(_) => 1,
            Node::Split { first, second, .. } => first.count() + second.count(),
        }
    }

    /// The leaf `*index` leaves on, counting down as leaves are passed.
    fn leaf_mut(&mut self, index: &mut usize) -> Option<&mut T> {
        match self {
            Node::Leaf(item) if *index == 0 => Some(item),
            Node::Leaf(_) => {
                *index -= 1;
                None
            }
            Node::Split { first, second, .. } => {
                let count = first.count();
                if *index < count {
                    first.leaf_mut(index)
                } else {
                    *index -= count;
                    second.leaf_mut(index)
                }
            }
        }
    }

    fn split_at(self, index: &mut usize, axis: Axis, item: &mut Option<T>) -> Node<T> {
        match self {
            Node::Leaf(old) if *index == 0 => match item.take() {
                Some(new) => Node::Split {
                    axis,
                    ratio: 0.5,
                    first: Box::new(Node::Leaf(old)),
                    second: Box::new(Node::Leaf(new)),
                },
                None => Node::Leaf(old),
            },
            Node::Leaf(old) => {
                *index -= 1;
                Node::Leaf(old)
            }
            Node::Split { axis: own, ratio, first, second } => {
                let count = first.count();
                let (first, second) = if *index < count {
                    (first.split_at(index, axis, item), *second)
                } else {
                    *index -= count;
                    (*first, second.split_at(index, axis, item))
                };
                Node::Split { axis: own, ratio, first: Box::new(first), second: Box::new(second) }
            }
        }
    }

    /// This node without leaf `*index`, and that leaf.
    fn remove(self, index: &mut usize) -> (Option<Node<T>>, Option<T>) {
        match self {
            Node::Leaf(item) if *index == 0 => (None, Some(item)),
            Node::Leaf(item) => {
                *index -= 1;
                (Some(Node::Leaf(item)), None)
            }
            Node::Split { axis, ratio, first, second } => {
                let count = first.count();
                let (first, second, removed) = if *index < count {
                    let (first, removed) = first.remove(index);
                    (first, Some(*second), removed)
                } else {
                    *index -= count;
                    let (second, removed) = second.remove(index);
                    (Some(*first), second, removed)
                };
                let node = match (first, second) {
                    (Some(first), Some(second)) => Node::Split {
                        axis,
                        ratio,
                        first: Box::new(first),
                        second: Box::new(second),
                    },
                    (Some(only), None) | (None, Some(only)) => only,
                    (None, None) => return (None, removed),
                };
                (Some(node), removed)
            }
        }
    }

    fn rects(&self, area: Rect, out: &mut Vec<Rect>) {
        match self {
            Node::Leaf(_) => out.push(area),
            Node::Split { axis, ratio, first, second } => {
                let (a, b) = divide(area, *axis, *ratio);
                first.rects(a, out);
                second.rects(b, out);
            }
        }
    }

    /// `Some(true)` when the divider moved, `Some(false)` when the leaf is
    /// in this node but no `axis` split encloses it, `None` when the leaf
    /// is not in this node.
    fn resize(&mut self, index: &mut usize, axis: Axis, delta: f32) -> Option<bool> {
        match self {
            Node::Leaf(_) if *index == 0 => Some(false),
            Node::Leaf(_) => {
                *index -= 1;
                None
            }
            Node::Split { axis: own, ratio, first, second } => {
                let count = first.count();
                let inner = if *index < count {
                    first.resize(index, axis, delta)
                } else {
                    *index -= count;
                    second.resize(index, axis, delta)
                };
                match inner {
                    Some(false) if *own == axis => {
                        *ratio = (*ratio + delta).clamp(MIN_RATIO, MAX_RATIO);
                        Some(true)
                    }
                    other => other,
                }
            }
        }
    }
}

/// `area` cut in two along `axis`, `ratio` of it for the first part.
fn divide(area: Rect, axis: Axis, ratio: f32) -> (Rect, Rect) {
    match axis {
        Axis::Horizontal => {
            let w = (area.w * ratio).round();
            let first = Rect { w, ..area };
            (first, Rect { x: area.x + w, w: area.w - w, ..area })
        }
        Axis::Vertical => {
            let h = (area.h * ratio).round();
            let first = Rect { h, ..area };
            (first, Rect { y: area.y + h, h: area.h - h, ..area })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0.0, y: 0.0, w: 100.0, h: 60.0 };

    fn names(layout: &Layout<char>) -> String {
        layout.leaves().into_iter().collect()
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    /// `a` on the left; `b` above `c` on the right; `c` focused.
    fn three() -> Layout<char> {
        let mut layout = Layout::new('a');
        layout.split(Axis::Horizontal, 'b');
        layout.split(Axis::Vertical, 'c');
        layout
    }

    #[test]
    fn leaves_are_placed_where_they_are() {
        let rect = |x: f32, y: f32, w: f32, h: f32| Rect {
            x: x * 1e3,
            y: y * 1e3,
            w: w * 1e3,
            h: h * 1e3,
        };
        let (a, b) = (rect(0.0, 0.0, 0.5, 1.0), rect(0.51, 0.0, 0.49, 0.5));
        let (c, d) = (rect(0.51, 0.51, 0.2, 0.49), rect(0.72, 0.51, 0.28, 0.49));
        let layout = Layout::placed(vec![("a", a), ("b", b), ("c", c), ("d", d)]);
        assert_eq!(layout.leaves(), [&"a", &"b", &"c", &"d"]);
        for (got, want) in layout.rects(rect(0.0, 0.0, 1.0, 1.0)).iter().zip([a, b, c, d]) {
            let near = |a: f32, b: f32| (a - b).abs() < 30.0;
            let same = near(got.x, want.x) && near(got.y, want.y);
            assert!(same && near(got.w, want.w) && near(got.h, want.h), "{got:?} {want:?}");
        }
        assert!(Layout::<u8>::placed(Vec::new()).is_empty());
        assert_eq!(Layout::placed(vec![(1, a), (2, a), (3, a)]).len(), 3);
    }

    #[test]
    fn splitting_places_and_focuses_the_new_leaf() {
        let layout = three();
        assert_eq!((names(&layout).as_str(), layout.focus()), ("abc", 2));
        assert_eq!(layout.focused(), Some(&'c'));
        let rects = layout.rects(AREA);
        assert_eq!(rects.len(), 3);
        assert_eq!(rects[0], rect(0.0, 0.0, 50.0, 60.0));
        assert_eq!(rects[1], rect(50.0, 0.0, 50.0, 30.0));
        assert_eq!(rects[2], rect(50.0, 30.0, 50.0, 30.0));
    }

    #[test]
    fn focus_moves_to_the_leaf_beside() {
        let mut layout = three();
        assert!(layout.move_focus(Direction::Up, AREA));
        assert_eq!(layout.focused(), Some(&'b'));
        assert!(!layout.move_focus(Direction::Up, AREA));
        assert!(!layout.move_focus(Direction::Right, AREA));
        assert!(layout.move_focus(Direction::Left, AREA));
        assert_eq!(layout.focused(), Some(&'a'));
        assert!(layout.move_focus(Direction::Right, AREA));
        assert_eq!(layout.focused(), Some(&'b'));
        assert!(layout.move_focus(Direction::Down, AREA));
        assert_eq!(layout.focused(), Some(&'c'));
        if let Some(item) = layout.focused_mut() {
            *item = 'z';
        }
        assert_eq!(names(&layout), "abz");
    }

    #[test]
    fn closing_gives_the_space_to_the_sibling() {
        let mut layout = three();
        assert_eq!(layout.close(1), Some('b'));
        assert_eq!((names(&layout).as_str(), layout.focused()), ("ac", Some(&'c')));
        assert_eq!(layout.rects(AREA)[1], rect(50.0, 0.0, 50.0, 60.0));
        assert_eq!(layout.close(1), Some('c'));
        assert_eq!((names(&layout).as_str(), layout.focused()), ("a", Some(&'a')));
        assert_eq!(layout.rects(AREA), vec![AREA]);
        assert_eq!(layout.close(3), None);
        assert_eq!(layout.close(0), Some('a'));
        assert!(layout.is_empty() && layout.focused().is_none());
        layout.split(Axis::Vertical, 'n');
        assert_eq!((names(&layout).as_str(), layout.focus()), ("n", 0));
    }

    #[test]
    fn closing_finished_leaves() {
        let mut layout = three();
        layout.set_focus(0);
        assert_eq!(layout.close_where(|item| *item != 'a'), vec!['b', 'c']);
        assert_eq!((names(&layout).as_str(), layout.focus()), ("a", 0));
    }

    #[test]
    fn resizing_moves_the_enclosing_divider() {
        let mut layout = three();
        // c is in a vertical split inside the horizontal one.
        assert!(layout.resize(Axis::Horizontal, -0.2));
        assert!(layout.resize(Axis::Vertical, 0.25));
        let rects = layout.rects(AREA);
        assert_eq!(rects[0], rect(0.0, 0.0, 30.0, 60.0));
        assert_eq!(rects[1], rect(30.0, 0.0, 70.0, 45.0));
        // Never below a tenth.
        assert!(layout.resize(Axis::Horizontal, -5.0));
        assert_eq!(layout.rects(AREA)[0].w, 10.0);
        let mut single = Layout::new('a');
        assert!(!single.resize(Axis::Horizontal, 0.1));
    }

    #[test]
    fn dividers_are_found_and_dragged() {
        let mut layout = three();
        let dividers = layout.dividers(AREA);
        assert_eq!(dividers.len(), 2);
        assert_eq!(dividers[0], Divider { axis: Axis::Horizontal, area: AREA, at: 50.0 });
        let right = rect(50.0, 0.0, 50.0, 60.0);
        assert_eq!(dividers[1], Divider { axis: Axis::Vertical, area: right, at: 30.0 });
        layout.drag_divider(1, 15.0, AREA);
        layout.drag_divider(0, 70.0, AREA);
        let rects = layout.rects(AREA);
        assert_eq!(rects[0], rect(0.0, 0.0, 70.0, 60.0));
        assert_eq!(rects[1], rect(70.0, 0.0, 30.0, 15.0));
        // Clamped to a tenth; unknown dividers are ignored.
        layout.drag_divider(0, -40.0, AREA);
        assert_eq!(layout.rects(AREA)[0].w, 10.0);
        layout.drag_divider(7, 0.0, AREA);
        assert!(Layout::new('a').dividers(AREA).is_empty());
    }
}
