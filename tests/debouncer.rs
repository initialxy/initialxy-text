use gtk4 as gtk;
use initialxy_text::features::Debouncer;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn pump_until(deadline: Duration, condition: impl Fn() -> bool) -> bool {
    let context = glib::MainContext::default();
    let end = Instant::now() + deadline;
    while Instant::now() < end {
        context.iteration(false);
        if condition() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    condition()
}

#[gtk::test]
fn schedule_fires_after_the_debounce_quiet_period() {
    let debouncer = Debouncer::new();
    let fired = Rc::new(Cell::new(false));
    let fired_cb = fired.clone();
    debouncer.schedule(move || fired_cb.set(true));
    // Not immediate: still quiet inside the debounce window.
    assert!(!pump_until(Duration::from_millis(100), || fired.get()));
    assert!(pump_until(Duration::from_secs(2), || fired.get()));
}

#[gtk::test]
fn invalidate_cancels_a_pending_schedule() {
    let debouncer = Debouncer::new();
    let fired = Rc::new(Cell::new(false));
    let fired_cb = fired.clone();
    debouncer.schedule(move || fired_cb.set(true));
    debouncer.invalidate();
    assert!(!pump_until(Duration::from_millis(500), || fired.get()));
}

#[gtk::test]
fn newer_schedule_supersedes_the_pending_one() {
    let debouncer = Debouncer::new();
    let first = Rc::new(Cell::new(false));
    let second = Rc::new(Cell::new(false));
    let first_cb = first.clone();
    debouncer.schedule(move || first_cb.set(true));
    let second_cb = second.clone();
    debouncer.schedule(move || second_cb.set(true));
    assert!(pump_until(Duration::from_secs(2), || second.get()));
    assert!(!first.get(), "superseded timer must not fire");
}

#[gtk::test]
fn next_and_is_current_track_the_latest_generation() {
    let debouncer = Debouncer::new();
    assert_eq!(debouncer.current(), 0);
    let (_, first) = debouncer.next();
    assert!(debouncer.is_current(first));
    let (_, second) = debouncer.next();
    assert!(!debouncer.is_current(first));
    assert!(debouncer.is_current(second));
    assert_eq!(debouncer.current(), second);
    debouncer.invalidate();
    assert!(!debouncer.is_current(second));
}
