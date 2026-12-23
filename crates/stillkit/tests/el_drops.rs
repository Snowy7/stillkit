//! Files dropped from other apps, headless: the innermost `on_drop_files` element under the
//! drag takes its `dropping` look (without running the view) and the dropped paths.

use std::path::PathBuf;
use std::time::Duration;

use stillkit::el::{El, Runtime, col, el, row, text};
use stillkit::{Op, Point, Rgba, Scheme, Style, Theme};

const IDLE: Rgba = Rgba::new(0.1, 0.1, 0.1, 1.0);
const HOT: Rgba = Rgba::new(0.0, 0.5, 1.0, 1.0);

#[derive(Default)]
struct S {
    outer: Vec<PathBuf>,
    inner: Vec<PathBuf>,
}

fn view(_: &S) -> El<S> {
    col().key("outer").pad(40.0).fill(IDLE).on_drop_files(|s: &mut S, p| s.outer = p.to_vec()).dropping(|e| e.fill(HOT)).child(
        el().key("inner").w(100.0).h(60.0).fill(IDLE).on_drop_files(|s: &mut S, p| s.inner = p.to_vec()).dropping(|e| e.fill(HOT)),
    )
}

fn hot(rt: &Runtime<S>, key: &str) -> bool {
    let r = rt.find(key).unwrap();
    rt.list().ops.iter().any(|op| matches!(op, Op::Fill { rect, color, .. } if *rect == r && *color == HOT))
}

#[test]
fn the_innermost_target_lights_up_and_takes_the_files() {
    let mut rt = Runtime::new(S::default(), view, Theme::new(Style::Solid, Scheme::Dark, stillkit::theme::SYSTEM_BLUE), (300, 300), 1.0).unwrap();
    rt.frame(Duration::ZERO);
    let inner = rt.find("inner").unwrap().center();
    let runs = rt.view_runs();
    rt.files_over(Some(inner));
    rt.frame(Duration::from_millis(16));
    assert!(hot(&rt, "inner") && !hot(&rt, "outer"), "only the innermost target");
    assert_eq!(rt.view_runs(), runs, "hover feedback runs no view");
    rt.files_over(Some(Point::new(5.0, 5.0)));
    rt.frame(Duration::from_millis(16));
    assert!(hot(&rt, "outer") && !hot(&rt, "inner"));
    rt.drop_files(inner.x, inner.y, vec![PathBuf::from("/tmp/a.glb"), PathBuf::from("/tmp/b.png")]);
    rt.frame(Duration::from_millis(16));
    assert_eq!(rt.state().inner.len(), 2);
    assert!(rt.state().outer.is_empty());
    assert!(!hot(&rt, "outer") && !hot(&rt, "inner"), "the look goes with the drop");
}

/// A window's caption lies over a page like this: where nothing takes a press, it is dragged.
#[test]
fn a_page_that_takes_files_and_its_scrolling_strip_let_a_window_be_dragged() {
    let view = |_: &S| {
        col().size(300.0).on_drop_files(|s: &mut S, p| s.outer = p.to_vec()).child(
            row()
                .key("strip")
                .w_full()
                .h(40.0)
                .scroll(stillkit::el::Axis::Horizontal)
                .on_wheel(|_: &mut S, _, _| false)
                .child(el().key("tab").w(80.0).h(30.0).on_press(|_: &mut S| {}))
                .child(text("Name").key("name").tooltip("The whole name"))
                .child(el().key("off").w(30.0).h(30.0).on_press(|_: &mut S| {}).disabled(true)),
        )
    };
    let mut rt = Runtime::new(S::default(), view, Theme::new(Style::Solid, Scheme::Dark, stillkit::theme::SYSTEM_BLUE), (300, 300), 1.0).unwrap();
    rt.frame(Duration::ZERO);
    let grabbed = |p: Point| rt.list().hits.iter().any(|h| h.grabs && h.contains(p));
    let at = |key: &str| rt.find(key).unwrap().center();
    assert!(grabbed(at("tab")) && grabbed(at("off")), "a control keeps its presses, also while disabled");
    assert!(!grabbed(at("name")), "a name with a tooltip is no control");
    assert!(!grabbed(Point::new(280.0, 20.0)), "the empty part of the strip");
    assert!(rt.list().hits.iter().any(|h| h.contains(Point::new(280.0, 20.0))), "which still scrolls and takes files");
}

#[test]
fn a_title_band_floating_over_a_picture_drags_the_window() {
    let view = |_: &S| {
        let button = |key: &'static str| el().key(key).w(40.0).h(30.0).on_press(|_: &mut S| {});
        el().size(300.0)
            .child(el().size(300.0).on_pointer(|_: &mut S, _, _| false).child(button("play").absolute(0.0, 200.0)))
            .child(row().w_full().h(40.0).absolute(0.0, 0.0).drags_window().child(button("back")))
    };
    let mut rt = Runtime::new(S::default(), view, Theme::new(Style::Solid, Scheme::Dark, stillkit::theme::SYSTEM_BLUE), (300, 300), 1.0).unwrap();
    rt.frame(Duration::ZERO);
    let grabbed = |p: Point| rt.list().hits.iter().any(|h| h.grabs && h.contains(p));
    let at = |key: &str| rt.find(key).unwrap().center();
    assert!(!grabbed(Point::new(200.0, 20.0)), "the band is over the picture");
    assert!(grabbed(at("back")) && grabbed(at("play")), "controls on and below the band keep their presses");
    assert!(rt.list().hits.iter().any(|h| h.contains(Point::new(200.0, 20.0))), "the picture still sees the pointer");
}
