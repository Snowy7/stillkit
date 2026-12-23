//! Frames where one scroll view moved: its pixels can be copied, and only what came into view
//! has to be drawn. Drawing is by far the most of a software frame.
use crate::{DisplayList, Op, Rect, scene::damaged};

/// A scroll view whose content moved between two frames.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Moved {
    /// The view, in whole device pixels.
    pub area: Rect,
    /// How far its content went down (up when negative), in device pixels.
    pub by: i32,
    /// What to draw once the pixels of `area` have been copied.
    pub damage: Vec<Rect>,
}

/// The scroll view that moved from `old` to `new`, or `None` when drawing the damage as usual
/// is as good.
pub(crate) fn moved(old: &DisplayList, new: &DisplayList) -> Option<Moved> {
    let mut found = None;
    find(&old.ops, &new.ops, Rect::new(-1e6, -1e6, 2e6, 2e6), &mut Vec::new(), &mut found);
    let (path, view, by) = found?;
    let area = Rect { left: view.left.ceil(), top: view.top.ceil(), right: view.right.floor(), bottom: view.bottom.floor() };
    let shift = by.abs() as f32;
    if shift >= area.height() || area.width() < 1.0 {
        return None;
    }
    // The old frame as it looks after the copy differs from the new one only here.
    let mut damage = damaged(&shifted(&old.ops, &path, by as f32), &new.ops);
    let strip = if by < 0 { Rect { top: area.bottom - shift, ..area } } else { Rect { bottom: area.top + shift, ..area } };
    damage.push(strip);
    if area != view {
        damage.extend(frame(view, area));
    }
    // Paint around the view was copied along with it: put it right where it was and where it went.
    let mut still = Vec::new();
    around(&old.ops, &path, area, &mut still);
    for rect in still.into_iter().filter(|rect| !rect.is_empty()) {
        damage.push(rect);
        damage.push(rect.offset(0.0, by as f32).intersect(area));
    }
    let damage = joined(damage)?;
    let left: f32 = damage.iter().map(size).sum();
    (left < size(&area) * 0.7).then_some(Moved { area, by, damage })
}

fn size(rect: &Rect) -> f32 {
    rect.width() * rect.height()
}

/// `regions` with those made one that cost no more together, or `None` when too many are
/// left. The edges of an outline overlap and stay apart: together they are all it surrounds.
fn joined(regions: Vec<Rect>) -> Option<Vec<Rect>> {
    let mut joined: Vec<Rect> = Vec::new();
    for mut rect in regions.into_iter().filter(|rect| !rect.is_empty()) {
        while let Some(index) = joined.iter().position(|old| size(&old.union(rect)) <= (size(old) + size(&rect)) * 1.1) {
            rect = rect.union(joined.swap_remove(index));
        }
        joined.push(rect);
        if joined.len() > 64 {
            return None;
        }
    }
    Some(joined)
}

/// The largest scroll view whose content moved: its place in `old`, what of it shows, how far.
fn find(old: &[Op], new: &[Op], clip: Rect, path: &mut Vec<usize>, found: &mut Option<(Vec<usize>, Rect, i32)>) {
    // Marker clips would cut what the groups between them show.
    if old.iter().any(|op| matches!(op, Op::Clip { .. } | Op::Unclip)) {
        return;
    }
    for (i, op) in old.iter().enumerate() {
        let (rect, before, after, scrolls) = match op {
            Op::Clipped { rect, ops } => {
                let same = new.iter().find_map(|op| match op {
                    Op::Clipped { rect: other, ops } if other == rect => Some(ops),
                    _ => None,
                });
                (rect, ops, same, true)
            }
            Op::RoundedClipped { rect, radius, ops } => {
                let same = new.iter().find_map(|op| match op {
                    Op::RoundedClipped { rect: other, radius: r, ops } if other == rect && r == radius => Some(ops),
                    _ => None,
                });
                (rect, ops, same, false)
            }
            _ => continue,
        };
        let Some(after) = after.filter(|after| *after != before) else { continue };
        let shows = clip.intersect(*rect);
        if shows.is_empty() {
            continue;
        }
        path.push(i);
        if scrolls && found.as_ref().is_none_or(|(_, r, _)| size(r) < size(&shows))
            && let Some(by) = distance(before, after)
        {
            *found = Some((path.clone(), shows, by));
        }
        find(before, after, shows, path, found);
        path.pop();
    }
}

/// How far most of `before` went down to become `after`. Rows look alike, so a few of them
/// vote; the frame is right whatever they say, only dearer.
fn distance(before: &[Op], after: &[Op]) -> Option<i32> {
    const ASKED: usize = 16;
    let mut votes: Vec<(i32, usize)> = Vec::new();
    for op in after.iter().step_by(after.len().div_ceil(ASKED).max(1)) {
        let here = op.bounds();
        for other in before.iter().filter(|other| std::mem::discriminant(*other) == std::mem::discriminant(op)) {
            let there = other.bounds();
            let by = here.top - there.top;
            if here.left != there.left || here.width() != there.width() || by.fract() != 0.0 {
                continue;
            }
            let mut other = other.clone();
            other.translate(0.0, by);
            if other == *op {
                match votes.iter_mut().find(|(d, _)| *d == by as i32) {
                    Some((_, n)) => *n += 1,
                    None => votes.push((by as i32, 1)),
                }
            }
        }
    }
    votes.into_iter().max_by_key(|&(by, n)| (n, -by.abs())).map(|(by, _)| by).filter(|by| *by != 0)
}

/// `ops` with the content of the group at `path` moved down by `by`.
fn shifted(ops: &[Op], path: &[usize], by: f32) -> Vec<Op> {
    let mut ops = ops.to_vec();
    if let Op::Clipped { ops: inner, .. } | Op::RoundedClipped { ops: inner, .. } = &mut ops[path[0]] {
        *inner = if let [_, rest @ ..] = path && !rest.is_empty() {
            shifted(inner, rest, by).into()
        } else {
            inner.iter().cloned().map(|mut op| { op.translate(0.0, by); op }).collect()
        };
    }
    ops
}

/// What is painted under or over the group at `path` and isn't one flat colour across `area`.
fn around(ops: &[Op], path: &[usize], area: Rect, still: &mut Vec<Rect>) {
    let mut level = ops;
    for &i in path {
        for op in level[..i].iter().chain(&level[i + 1..]) {
            painted(op, area, still);
        }
        level = match &level[i] {
            Op::RoundedClipped { rect, radius, ops } => {
                still.extend(corners(*rect, *radius).map(|corner| corner.intersect(area)));
                ops
            }
            Op::Clipped { ops, .. } => ops,
            _ => return,
        };
    }
}

/// Where in `area` the paint of `op` isn't the same everywhere: a group that shows little
/// counts for that little, a flat colour over all of it for its round corners only, and an
/// outline for its edges.
fn painted(op: &Op, area: Rect, out: &mut Vec<Rect>) {
    match op {
        Op::Clipped { rect, ops } | Op::RoundedClipped { rect, ops, .. } => {
            let inside = rect.intersect(area);
            if !inside.is_empty() {
                // Its own edge cuts a flat colour that covers all of what it shows.
                let mut inner = Vec::new();
                ops.iter().for_each(|op| painted(op, inside, &mut inner));
                let radius = if let Op::RoundedClipped { radius, .. } = op { *radius } else { 0.0 };
                let whole = inside != area || radius > 0.0;
                let flat = |op: &Op| matches!(op, Op::Fill { rect, .. } if rect.intersect(inside) == inside);
                if whole && ops.iter().any(flat) {
                    inner = vec![inside];
                }
                out.extend(inner);
            }
        }
        // A focus ring that doesn't show is still in the list.
        Op::Fill { color, .. } | Op::Stroke { color, .. } if color.a == 0.0 => {}
        Op::Fill { rect, radius, .. } if rect.intersect(area) == area => {
            out.extend(corners(*rect, *radius).map(|corner| corner.intersect(area)));
        }
        Op::Stroke { rect, radius, width, .. } => {
            let outer = op.bounds();
            let edges = frame(outer, rect.inflate(-width / 2.0 - 1.0));
            out.extend(edges.into_iter().chain(corners(outer, radius + width + 2.0)).map(|edge| edge.intersect(area)));
        }
        op => out.push(op.bounds().intersect(area)),
    }
}

fn corners(rect: Rect, radius: f32) -> [Rect; 4] {
    let r = radius.ceil();
    let at = |x, y| Rect::new(x, y, r, r);
    [
        at(rect.left, rect.top),
        at(rect.right - r, rect.top),
        at(rect.left, rect.bottom - r),
        at(rect.right - r, rect.bottom - r),
    ]
}

/// The pixels at the edges of `outer` that `inner` leaves out.
fn frame(outer: Rect, inner: Rect) -> [Rect; 4] {
    [
        Rect { bottom: inner.top, ..outer },
        Rect { top: inner.bottom, ..outer },
        Rect { right: inner.left, ..outer },
        Rect { left: inner.right, ..outer },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PixelRect, Rgba, TextStyle, Ui, render::Canvas};

    const SIZE: (u32, u32) = (220, 200);

    /// A window with a header, a list scrolled to `at`, its scrollbar, and maybe a menu over it.
    fn window(at: i32, hover: Option<i32>, menu: bool) -> DisplayList {
        let whole = Rect::new(0.0, 0.0, SIZE.0 as f32, SIZE.1 as f32);
        let view = Rect::new(20.0, 40.0, 180.0, 150.0);
        let mut rows = Vec::new();
        for i in 0..40 {
            let top = 40.0 + (i * 24 - at) as f32;
            if top + 24.0 < view.top || top > view.bottom {
                continue;
            }
            if hover == Some(i) {
                rows.push(Op::Fill { rect: Rect::new(24.0, top, 172.0, 24.0), radius: 6.0, color: Rgba::new(1.0, 1.0, 1.0, 0.1) });
            }
            rows.push(Op::Fill { rect: Rect::new(30.0, top + 6.0, 12.0, 12.0), radius: 3.0, color: Rgba::new(0.9, 0.7, 0.2, 1.0) });
            rows.push(Op::Text {
                rect: Rect::new(50.0, top + 3.0, 120.0, 18.0),
                text: format!("Row number {i}").into(),
                style: TextStyle::new("Segoe UI", 13.0),
                color: Rgba::new(1.0, 1.0, 1.0, 1.0),
            });
        }
        let mut ops = vec![
            Op::Fill { rect: whole, radius: 0.0, color: Rgba::new(0.1, 0.1, 0.12, 0.8) },
            Op::Fill { rect: Rect::new(20.0, 10.0, 180.0, 180.0), radius: 10.0, color: Rgba::new(0.2, 0.2, 0.25, 0.9) },
            Op::Clipped { rect: view, ops: rows.into() },
            Op::Fill { rect: Rect::new(192.0, 44.0 + (at / 8) as f32, 6.0, 30.0), radius: 3.0, color: Rgba::new(1.0, 1.0, 1.0, 0.4) },
        ];
        // What holds popups spans the list even while there are none, and so does its focus ring.
        ops.push(Op::Clipped { rect: whole, ops: Vec::new().into() });
        ops.push(Op::Stroke { rect: view, radius: 6.0, width: 2.0, color: Rgba::new(0.2, 0.5, 1.0, if menu { 0.0 } else { 1.0 }) });
        if menu {
            ops.push(Op::Fill { rect: Rect::new(90.0, 80.0, 70.0, 50.0), radius: 8.0, color: Rgba::new(0.4, 0.1, 0.1, 0.7) });
        }
        DisplayList { ops: vec![Op::RoundedClipped { rect: whole, radius: 8.0, ops: ops.into() }], ..DisplayList::default() }
    }

    fn pixels(canvas: &Canvas) -> Vec<u8> {
        let mut out = Vec::new();
        canvas.read(PixelRect::full(SIZE.0, SIZE.1), |_, row| out.extend_from_slice(row)).unwrap();
        out
    }

    #[test]
    fn copied_frames_are_the_frames_drawn_whole() {
        let mut ui = Ui::new().unwrap();
        let canvas = Canvas::new(&ui, SIZE.0, SIZE.1).unwrap();
        let fresh = Canvas::new(&ui, SIZE.0, SIZE.1).unwrap();
        let full = PixelRect::full(SIZE.0, SIZE.1);
        let mut old = window(0, None, false);
        canvas.draw(&mut ui.text, &old, full).unwrap();
        let mut copies = 0;
        for (at, hover, menu) in [
            (7, None, false), (31, Some(3), false), (90, Some(5), false), (90, Some(6), false), (72, Some(6), true),
            (110, None, true), (111, None, false), (230, None, false), (180, None, false), (600, None, false),
        ] {
            let new = window(at, hover, menu);
            let regions = |damage: &[Rect]| damage.iter().filter_map(|r| r.pixels(SIZE.0, SIZE.1)).collect::<Vec<_>>();
            match moved(&old, &new) {
                Some(m) => {
                    copies += 1;
                    canvas.shift(m.area.pixels(SIZE.0, SIZE.1).unwrap(), m.by).unwrap();
                    canvas.draw_regions(&mut ui.text, &new, &regions(&m.damage)).unwrap();
                }
                None => canvas.draw_regions(&mut ui.text, &new, &regions(&new.damage_regions(&old))).unwrap(),
            }
            fresh.draw(&mut ui.text, &new, full).unwrap();
            let apart = pixels(&canvas).iter().zip(pixels(&fresh)).filter(|(a, b)| a.abs_diff(*b) > 1).count();
            assert_eq!(apart, 0, "scrolled to {at}");
            old = new;
        }
        assert!(copies >= 5, "{copies} frames were copied");
    }

    #[test]
    fn a_small_step_leaves_little_to_draw_and_a_jump_is_drawn_as_usual() {
        let m = moved(&window(48, None, false), &window(60, None, false)).unwrap();
        assert_eq!((m.area, m.by), (Rect::new(20.0, 40.0, 180.0, 150.0), -12));
        let left: f32 = m.damage.iter().map(size).sum();
        assert!(left < 180.0 * 150.0 * 0.45, "{left} of 27000: {:?}", m.damage);
        assert_eq!(moved(&window(0, None, false), &window(700, None, false)), None);
        assert_eq!(moved(&window(48, None, false), &window(48, Some(3), false)), None, "nothing moved");
    }
}
