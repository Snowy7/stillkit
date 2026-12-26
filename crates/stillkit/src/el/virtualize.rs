//! Virtual lists: a scroll view whose view builds only the rows in sight (plus half a viewport's
//! worth either side), between spacers that keep the scroll extent exact. When scrolling
//! nears the edge of what was built, the runtime runs the view again in the same frame, with
//! the new place in [`virtual_list`]'s reach.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;

use super::element::{Axis, El, Key, col, el};

/// How much is built out of sight on each side, in viewports. Every row costs its elements,
/// layout and pictures whether it is seen or not, on every run of the view.
const AHEAD: f32 = 0.5;
/// The viewport (design px) assumed until the first layout tells it. A taller one builds its
/// missing rows in the same frame.
const UNSEEN: f32 = 800.0;

/// What a virtual list built: its row count and height (design px) and the rows it holds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Virt {
    pub count: usize,
    pub row: f32,
    pub built: Range<usize>,
    pub variable: Option<VirtualRows>,
}

impl Virt {
    /// The rows in sight at `offset` in a `viewport` (design px).
    pub fn visible(&self, offset: f32, viewport: f32) -> Range<usize> {
        if let Some(rows) = &self.variable {
            let rows = rows.0.borrow();
            return rows.at(offset)..(rows.at(offset + viewport) + 1).min(self.count);
        }
        let first = (offset / self.row).floor().max(0.0) as usize;
        let last = ((offset + viewport) / self.row).ceil().max(0.0) as usize;
        first.min(self.count)..last.min(self.count)
    }

    /// Whether the rows in sight left what was built.
    pub fn stale(&self, offset: f32, viewport: f32) -> bool {
        let seen = self.visible(offset, viewport);
        !seen.is_empty() && (seen.start < self.built.start || seen.end > self.built.end)
    }
}

thread_local! {
    /// Each virtual list's offset and viewport (design px) while the view runs.
    static VIEWPORTS: RefCell<HashMap<Key, (f32, f32)>> = RefCell::new(HashMap::new());
}

/// Runs `view` with the virtual lists' places in reach.
pub(crate) fn with_viewports<T>(places: HashMap<Key, (f32, f32)>, view: impl FnOnce() -> T) -> T {
    VIEWPORTS.with_borrow_mut(|v| *v = places);
    let out = view();
    VIEWPORTS.with_borrow_mut(HashMap::clear);
    out
}

/// A vertical list of `count` rows each `row` design px tall that builds only those near
/// sight: `rows(range)` makes the rows in `range`, in order, each exactly `row` tall (taller
/// rows overlap, shorter ones leave gaps). Key it: the key finds its scroll place across
/// view runs. Size it like any scroll view (`h`, `grow`).
///
/// ```ignore
/// virtual_list("hierarchy", s.rows.len(), 22.0, |range| range.map(|i| row_of(&s.rows[i])).collect())
///     .grow(1.0)
/// ```
///
/// Scrolling runs no view while the rows in sight stay within what was built (half a viewport's
/// worth either side); past it, the runtime runs the view again in the same frame.
pub fn virtual_list<S: 'static>(
    key: impl Into<Key>,
    count: usize,
    row: f32,
    rows: impl FnOnce(Range<usize>) -> Vec<El<S>>,
) -> El<S> {
    let key = key.into();
    let row = row.max(1.0);
    let (offset, viewport) = VIEWPORTS
        .with_borrow(|v| v.get(&key).copied())
        .unwrap_or((0.0, 0.0));
    let viewport = if viewport > 0.0 { viewport } else { UNSEEN };
    let first = ((offset - AHEAD * viewport) / row).floor().max(0.0) as usize;
    let last = (((offset + (1.0 + AHEAD) * viewport) / row).ceil().max(0.0) as usize).min(count);
    let first = first.min(last);
    let built = first..last;
    let content = rows(built.clone());
    let mut list = col()
        .key(key)
        .scroll(Axis::Vertical)
        .child(el().h(first as f32 * row).key("virtual/before"))
        .children(content)
        .child(el().h((count - last) as f32 * row).key("virtual/after"));
    list.virt = Some(Virt {
        count,
        row,
        built,
        variable: None,
    });
    list
}

/// App-owned keyed measurements. Clones share the cache; use one per list.
#[derive(Debug, Clone)]
pub struct VirtualRows(std::rc::Rc<RefCell<Measurements>>);
#[derive(Debug, Clone, Copy, PartialEq)]
enum Go {
    /// It comes to the top.
    Top,
    /// Only as far as it takes to see it.
    Near,
}
#[derive(Debug)]
struct Measurements {
    keys: Vec<Key>,
    index: HashMap<Key, usize>,
    heights: HashMap<Key, f32>,
    sums: Vec<f32>,
    estimate: f32,
    min_height: f32,
    anchor: Option<(Key, f32)>,
    offset: f32,
    /// The row to go to, and how.
    pending: Option<(Key, Go)>,
    /// A reveal moved the anchor: the scroll view jumps there instead of following.
    jump: bool,
    focused: Option<Key>,
    reordered: bool,
}
impl Measurements {
    fn height(&self, i: usize) -> f32 {
        self.heights
            .get(&self.keys[i])
            .copied()
            .unwrap_or(self.estimate)
    }
    fn prefix(&self, mut i: usize) -> f32 {
        let mut sum = 0.;
        while i > 0 {
            sum += self.sums[i];
            i &= i - 1;
        }
        sum
    }
    fn add(&mut self, mut i: usize, delta: f32) {
        i += 1;
        while i < self.sums.len() {
            self.sums[i] += delta;
            i += i & i.wrapping_neg();
        }
    }
    fn at(&self, offset: f32) -> usize {
        let (mut lo, mut hi) = (0, self.keys.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.prefix(mid + 1) <= offset {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo.min(self.keys.len().saturating_sub(1))
    }
    /// The offset that shows a key, when that isn't where the view is.
    fn go(&self, key: &Key, go: Go, offset: f32, viewport: f32) -> Option<f32> {
        let &i = self.index.get(key)?;
        let (top, height) = (self.prefix(i), self.height(i));
        let bottom = top + height - viewport;
        if go == Go::Top || (top < offset && offset - top < viewport) {
            Some(top)
        } else if (bottom..=top).contains(&offset) {
            None
        } else if bottom > offset && bottom - offset < viewport {
            Some(bottom)
        } else {
            Some((top - (viewport - height) / 2.).max(0.))
        }
    }
    fn anchored(&self) -> f32 {
        self.anchor
            .as_ref()
            .and_then(|(k, within)| self.index.get(k).map(|&i| self.prefix(i) + within))
            .unwrap_or(self.offset)
    }
}
impl VirtualRows {
    /// Estimates unmeasured rows in design pixels.
    pub fn new(estimate: f32) -> Self {
        Self(std::rc::Rc::new(RefCell::new(Measurements {
            keys: Vec::new(),
            index: HashMap::new(),
            heights: HashMap::new(),
            sums: vec![0.],
            estimate: if estimate.is_finite() {
                estimate.max(1.)
            } else {
                24.
            },
            min_height: if estimate.is_finite() {
                estimate.max(1.)
            } else {
                24.
            },
            anchor: None,
            offset: 0.,
            pending: None,
            jump: false,
            focused: None,
            reordered: false,
        })))
    }
    /// Replaces the order, retaining measurements by key and the reader's anchor.
    pub fn set_keys(&self, keys: impl IntoIterator<Item = impl Into<Key>>) {
        let mut m = self.0.borrow_mut();
        m.reordered = true;
        m.keys = keys.into_iter().map(Into::into).collect();
        m.index = m
            .keys
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, k)| (k, i))
            .collect();
        assert_eq!(
            m.keys.len(),
            m.index.len(),
            "virtual row keys must be unique"
        );
        let Measurements { index, heights, .. } = &mut *m;
        heights.retain(|k, _| index.contains_key(k));
        m.sums = vec![0.; m.keys.len() + 1];
        for i in 1..m.sums.len() {
            let height = m.height(i - 1);
            m.sums[i] += height;
            let parent = i + (i & i.wrapping_neg());
            if parent < m.sums.len() {
                let sum = m.sums[i];
                m.sums[parent] += sum;
            }
        }
    }
    /// [`set_keys`](Self::set_keys) for rows whose heights are known: every place is right before
    /// its row is built.
    pub fn set_rows(&self, rows: impl IntoIterator<Item = (impl Into<Key>, f32)>) {
        let (keys, heights): (Vec<Key>, Vec<f32>) =
            rows.into_iter().map(|(k, h)| (k.into(), h.max(1.))).unzip();
        {
            let mut m = self.0.borrow_mut();
            // It says how many estimated rows may be in sight, and none are.
            m.min_height = f32::INFINITY;
            m.heights = keys.iter().cloned().zip(heights).collect();
        }
        self.set_keys(keys);
    }
    /// The row at the top of the view.
    pub fn top(&self) -> usize {
        let m = self.0.borrow();
        m.at(m.offset)
    }
    /// Reveals a key on the next app update, even when its element is not built.
    pub fn reveal(&self, key: impl Into<Key>) {
        self.0.borrow_mut().pending = Some((key.into(), Go::Top));
    }
    /// Makes sure a key can be seen on the next app update: nothing moves when all of it is in
    /// sight, and one that is far away comes to the middle.
    pub fn show(&self, key: impl Into<Key>) {
        self.0.borrow_mut().pending = Some((key.into(), Go::Near));
    }
    /// Clears measurements after a width or font change, retaining the anchor.
    pub fn invalidate(&self) {
        self.0.borrow_mut().heights.clear();
        let keys = self.0.borrow().keys.clone();
        self.set_keys(keys);
    }
    pub(crate) fn prepare(&self, offset: f32, focused: Option<Key>) {
        let mut m = self.0.borrow_mut();
        // A model edit may already have changed the order since the last frame.
        if !m.reordered {
            let i = m.at(offset);
            m.anchor = m.keys.get(i).cloned().map(|k| (k, offset - m.prefix(i)));
        }
        m.offset = offset;
        m.focused = focused;
    }
    pub(crate) fn track(&self, offset: f32) {
        let focused = self.0.borrow().focused.clone();
        self.prepare(offset, focused);
    }
    pub(crate) fn measure(&self, key: &Key, height: f32) -> bool {
        let mut m = self.0.borrow_mut();
        let Some(&i) = m.index.get(key) else {
            return false;
        };
        let height = height.max(1.);
        let delta = height - m.height(i);
        if delta.abs() < 0.5 {
            return false;
        }
        m.min_height = m.min_height.min(height);
        m.heights.insert(key.clone(), height);
        m.add(i, delta);
        true
    }
    pub(crate) fn offset(&self) -> f32 {
        self.0.borrow().anchored()
    }
    /// Whether a reveal asked the scroll view to jump to [`offset`](Self::offset) (taken once).
    pub(crate) fn take_jump(&self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().jump)
    }
}
/// Builds natural-height rows near sight, keeping a focused row outside that range.
/// Each row receives its model key automatically.
pub fn variable_list<S: 'static>(
    key: impl Into<Key>,
    rows: &VirtualRows,
    mut build: impl FnMut(usize) -> El<S>,
) -> El<S> {
    let key = key.into();
    let (_, viewport) = VIEWPORTS
        .with_borrow(|v| v.get(&key).copied())
        .unwrap_or((0., 0.));
    let mut m = rows.0.borrow_mut();
    let viewport = if viewport > 0. { viewport } else { UNSEEN };
    let mut offset = m.anchored();
    if let Some(to) = m.pending.take().and_then(|(k, go)| m.go(&k, go, offset, viewport)) {
        offset = to;
        let i = m.at(to);
        m.anchor = Some((m.keys[i].clone(), to - m.prefix(i)));
        m.offset = to;
        m.jump = true;
    }
    m.reordered = false;
    let count = m.keys.len();
    let first = m.at((offset - AHEAD * viewport).max(0.));
    let minimum_rows = (viewport * (1. + 2. * AHEAD) / m.min_height).ceil() as usize;
    let last = (m.at(offset + (1. + AHEAD) * viewport) + 1)
        .max(first.saturating_add(minimum_rows))
        .min(count);
    let built = first..last;
    let mut indices: Vec<usize> = built.clone().collect();
    if let Some(i) = m.focused.as_ref().and_then(|k| m.index.get(k)).copied() {
        indices.push(i);
    }
    indices.sort_unstable();
    indices.dedup();
    let mut list = col().key(key).scroll(Axis::Vertical);
    let mut end = 0;
    for i in indices {
        if i > end {
            list = list.child(
                el().h(m.prefix(i) - m.prefix(end))
                    .key(format!("virtual/gap/{i}")),
            );
        }
        list = list.child(build(i).key(m.keys[i].clone()));
        end = i + 1;
    }
    list = list.child(el().h(m.prefix(count) - m.prefix(end)).key("virtual/after"));
    drop(m);
    list.virt = Some(Virt {
        count,
        row: 1.,
        built,
        variable: Some(rows.clone()),
    });
    list
}
impl PartialEq for VirtualRows {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_heights_place_every_row_before_it_is_built() {
        let rows = VirtualRows::new(20.);
        rows.set_rows([("a", 40.), ("b", 100.), ("c", 60.)]);
        let _: El<()> = variable_list("list", &rows, |_| el());
        rows.prepare(150., None);
        assert_eq!(rows.top(), 2);
        // Another width: the row in sight stays where it is, whatever is above it.
        rows.set_rows([("a", 40.), ("b", 300.), ("c", 60.)]);
        assert_eq!(rows.offset(), 350.);
        assert!(!rows.measure(&Key::from("c"), 60.), "nothing is left to find out");
    }

    #[test]
    fn showing_a_row_moves_only_as_far_as_it_takes() {
        let rows = VirtualRows::new(20.);
        rows.set_rows((0..100).map(|i| (format!("{i}"), 50.)));
        let go = |i: usize, go| {
            let m = rows.0.borrow();
            m.go(&format!("{i}").into(), go, 1000., 400.)
        };
        assert_eq!(go(22, Go::Near), None);
        assert_eq!(go(22, Go::Top), Some(1100.));
        assert_eq!(go(19, Go::Near), Some(950.), "the one above");
        assert_eq!(go(28, Go::Near), Some(1050.), "the one below");
        assert_eq!(go(60, Go::Near), Some(2825.), "far away: in the middle");
        assert_eq!(go(0, Go::Near), Some(0.));
    }

    #[test]
    fn rows_in_sight_and_staleness() {
        let v = Virt {
            count: 1000,
            row: 20.0,
            built: 10..70,
            variable: None,
        };
        assert_eq!(v.visible(400.0, 200.0), 20..30);
        assert!(!v.stale(400.0, 200.0));
        assert!(v.stale(1300.0, 200.0), "past the end of what was built");
        assert!(v.stale(100.0, 200.0), "before its start");
        assert_eq!(
            v.visible(19_990.0, 200.0),
            999..1000,
            "clamped to the count"
        );
    }
}
