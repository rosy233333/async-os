//! Standalone host tests: rustc --edition=2021 --test --cfg 'feature="irq"'
//! modules/sync/src/wait_queue_host.rs -o target/wait-host && target/wait-host
extern crate alloc;
extern crate self as axhal;
extern crate self as spinlock;
extern crate self as task_api;

mod wait_queue;

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::task::{Context, Poll, Wake, Waker};
use wait_queue::WaitQueue;

pub struct SpinNoIrq<T>(Mutex<T>);
impl<T> SpinNoIrq<T> {
    pub const fn new(value: T) -> Self { Self(Mutex::new(value)) }
    pub fn lock(&self) -> MutexGuard<'_, T> { self.0.lock().unwrap() }
}

thread_local! {
    static NOW: Cell<u64> = const { Cell::new(0) };
    static ALARMS: RefCell<Vec<(u64, Waker)>> = const { RefCell::new(Vec::new()) };
}
pub mod time {
    pub type TimeValue = u64;
    pub fn current_time() -> u64 { super::NOW.get() }
}
pub fn set_alarm_wakeup(at: u64, w: Waker) {
    ALARMS.with_borrow_mut(|a| a.push((at, w)));
}
pub fn cancel_alarm(w: &Waker) {
    ALARMS.with_borrow_mut(|a| a.retain(|(_, other)| !other.will_wake(w)));
}

#[derive(Default)]
struct Counter(AtomicUsize);
impl Wake for Counter {
    fn wake(self: Arc<Self>) { self.0.fetch_add(1, SeqCst); }
}
fn poll<F: Future + Unpin>(f: &mut F, w: &Waker) -> Poll<F::Output> {
    Pin::new(f).poll(&mut Context::from_waker(w))
}

#[test]
fn unrelated_poll_and_waker_change() {
    let q = WaitQueue::new();
    let old = Arc::new(Counter::default());
    let new = Arc::new(Counter::default());
    let mut f = q.wait();
    assert!(poll(&mut f, &old.clone().into()).is_pending());
    let w = new.clone().into();
    assert!(poll(&mut f, &w).is_pending());
    assert!(!q.notify_task(&old.clone().into()));
    assert!(q.notify_task(&w));
    assert!(poll(&mut f, &w).is_ready());
    assert_eq!(old.0.load(SeqCst), 0);
    assert_eq!(new.0.load(SeqCst), 1);
    assert!(!q.notify_one());
}

#[test]
fn condition_recheck_and_early_notify() {
    let q = WaitQueue::new();
    let count = Arc::new(Counter::default());
    let w = count.clone().into();
    let calls = Cell::new(0);
    let mut f = q.wait_until(|| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 { assert!(q.notify_one()); }
        calls.get() == 4
    });
    assert!(poll(&mut f, &w).is_pending());
    assert_eq!(count.0.load(SeqCst), 1);
    assert!(poll(&mut f, &w).is_ready());
    assert!(!q.notify_one());
}

#[test]
fn independent_alarms_and_late_callback() {
    let q = WaitQueue::new();
    let count = Arc::new(Counter::default());
    let w = count.clone().into();
    let mut a = q.wait_timeout(5);
    let mut b = q.wait_timeout_until(10, || false);
    for _ in 0..3 {
        assert!(poll(&mut a, &w).is_pending());
        assert!(poll(&mut b, &w).is_pending());
    }
    let late = ALARMS.with_borrow(|v| { assert_eq!(v.len(), 2); v[0].1.clone() });
    drop(a);
    late.wake();
    assert_eq!(count.0.load(SeqCst), 0);
    ALARMS.with_borrow(|v| assert_eq!(v.len(), 1));
    assert!(q.notify_one());
    assert!(poll(&mut b, &w).is_pending());
    NOW.set(10);
    assert_eq!(poll(&mut b, &w), Poll::Ready(true));
    assert!(!q.notify_one());
    ALARMS.with_borrow(|v| assert!(v.is_empty()));
}

#[test]
fn cancellation_preserves_next_waiter() {
    let q = WaitQueue::new();
    let w = Arc::new(Counter::default()).into();
    let mut first = q.wait();
    let mut second = q.wait_timeout(9);
    assert!(poll(&mut first, &w).is_pending());
    assert!(poll(&mut second, &w).is_pending());
    drop(first);
    std::thread::scope(|s| { s.spawn(|| q.notify_one()); });
    assert_eq!(poll(&mut second, &w), Poll::Ready(false));
    q.notify_all();
    ALARMS.with_borrow(|v| assert!(v.is_empty()));
}
