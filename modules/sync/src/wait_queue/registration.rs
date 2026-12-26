//! Async waits keep a registration, never an IRQ guard, across Pending.
use super::*;
use alloc::{collections::VecDeque, sync::Arc};
#[cfg(feature = "irq")]
use alloc::task::Wake;

struct Node {
    target: SpinNoIrq<Option<Waker>>,
}

// Alarm identity is per registration, not per task. Serialize forwarding with
// cancellation: vsched2's task Waker does not itself own a task reference.
#[cfg(feature = "irq")]
impl Wake for Node {
    fn wake(self: Arc<Self>) {
        if let Some(waker) = self.target.lock().as_ref() {
            waker.wake_by_ref();
        }
    }
}

pub(super) struct Waiters(VecDeque<Arc<Node>>);

impl Waiters {
    pub(super) const fn new() -> Self {
        Self(VecDeque::new())
    }

    pub(super) fn notify_task(&mut self, waker: &Waker) -> bool {
        let index = self.0.iter().position(|node| {
            node.target.lock().as_ref().is_some_and(|w| w.will_wake(waker))
        });
        index.is_some_and(|i| self.notify(i))
    }

    fn notify(&mut self, index: usize) -> bool {
        let Some(node) = self.0.remove(index) else { return false };
        if let Some(waker) = node.target.lock().as_ref() {
            waker.wake_by_ref();
        }
        true
    }

    pub(super) fn notify_one(&mut self) -> bool {
        self.notify(0)
    }

    pub(super) fn notify_all(&mut self) {
        while self.notify_one() {}
    }
}

pub(super) struct Registration<'a> {
    queue: &'a WaitQueue,
    node: Option<Arc<Node>>,
    #[cfg(feature = "irq")]
    alarm: Option<Waker>,
}

impl<'a> Registration<'a> {
    pub(super) fn new(queue: &'a WaitQueue) -> Self {
        Self {
            queue,
            node: None,
            #[cfg(feature = "irq")]
            alarm: None,
        }
    }

    // Queue membership and notify are serialized by the same IRQ-saving lock.
    // A notification after unlock but before Pending sets Yield on the running
    // task; vsched2's finish consumes it under the task state lock.
    fn register(&mut self, waker: &Waker, conditional: bool) -> bool {
        let first = self.node.is_none();
        let node = self.node.get_or_insert_with(|| Arc::new(Node {
            target: SpinNoIrq::new(None),
        }));
        let mut queue = self.queue.queue.lock();
        let queued = !first && queue.0.iter().any(|n| Arc::ptr_eq(n, node));
        if !first && !queued && !conditional {
            return true;
        }
        *node.target.lock() = Some(waker.clone());
        if !queued {
            queue.0.push_back(node.clone());
        }
        false
    }

    pub(super) fn poll(&mut self, cx: &Context<'_>, condition: Option<&dyn Fn() -> bool>) -> Poll<()> {
        if condition.is_some_and(|f| f())
            || self.register(cx.waker(), condition.is_some())
            || condition.is_some_and(|f| f())
        {
            self.clear();
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    #[cfg(feature = "irq")]
    pub(super) fn poll_timeout(
        &mut self,
        cx: &Context<'_>,
        deadline: TimeValue,
        condition: Option<&dyn Fn() -> bool>,
    ) -> Poll<bool> {
        if current_time() >= deadline {
            self.clear();
            return Poll::Ready(true);
        }
        if self.poll(cx, condition).is_ready() {
            return Poll::Ready(current_time() >= deadline);
        }
        if self.alarm.is_none() {
            let alarm = Waker::from(self.node.as_ref().unwrap().clone());
            set_alarm_wakeup(deadline, alarm.clone());
            self.alarm = Some(alarm);
        }
        if current_time() >= deadline {
            self.clear();
            return Poll::Ready(true);
        }
        Poll::Pending
    }

    fn clear(&mut self) {
        if let Some(node) = self.node.take() {
            let mut queue = self.queue.queue.lock();
            if let Some(i) = queue.0.iter().position(|n| Arc::ptr_eq(n, &node)) {
                queue.0.remove(i);
            }
            node.target.lock().take();
        }
        #[cfg(feature = "irq")]
        if let Some(alarm) = self.alarm.take() {
            cancel_alarm(&alarm);
        }
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.clear();
    }
}
