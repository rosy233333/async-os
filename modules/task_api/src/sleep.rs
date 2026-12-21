use core::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};
use kernel_guard::{BaseGuard, NoPreemptIrqSave};

pub struct SleepFuture {
    #[cfg(feature = "irq")]
    _has_sleep: bool,
    deadline: axhal::time::TimeValue,
}

impl SleepFuture {
    /// 保留原有构造签名；调度器接口自身处理 IRQ 保存，不再使用该值。
    pub fn new(
        deadline: axhal::time::TimeValue,
        _irq_state: <NoPreemptIrqSave as BaseGuard>::State,
    ) -> Self {
        Self {
            #[cfg(feature = "irq")]
            _has_sleep: false,
            deadline,
        }
    }
}

impl Future for SleepFuture {
    type Output = bool;
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let deadline = this.deadline;
        #[cfg(feature = "thread-api")]
        return Poll::Ready(axhal::time::current_time() >= deadline);
        #[cfg(not(feature = "thread-api"))]
        {
            #[cfg(feature = "irq")]
            if !this._has_sleep {
                this._has_sleep = true;
                crate::set_alarm_wakeup(deadline, _cx.waker().clone());
                Poll::Pending
            } else {
                crate::cancel_alarm(_cx.waker());
                Poll::Ready(axhal::time::current_time() >= deadline)
            }
            #[cfg(not(feature = "irq"))]
            {
                axhal::time::busy_wait_until(deadline);
                Poll::Ready(true)
            }
        }
    }
}

impl core::fmt::Debug for SleepFuture {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("SleepFuture")
    }
}
