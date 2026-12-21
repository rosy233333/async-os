use core::{
    future::Future,
    mem::ManuallyDrop,
    ops::Deref,
    pin::Pin,
    task::{Context, Poll},
};
use kernel_guard::{BaseGuard, NoPreemptIrqSave};
use taskctx::TaskRef;

pub struct JoinFuture {
    _task: TaskRef,
    res: Option<i32>,
}

impl JoinFuture {
    /// 保留原有构造签名；调度器接口自身处理 IRQ 保存，不再使用该值。
    pub fn new(
        _task: TaskRef,
        res: Option<i32>,
        _irq_state: <NoPreemptIrqSave as BaseGuard>::State,
    ) -> Self {
        Self { _task, res }
    }
}

impl Future for JoinFuture {
    type Output = Option<i32>;

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        #[cfg(feature = "thread-api")]
        {
            assert!(this.res.is_some());
            return Poll::Ready(this.res.take());
        }
        #[cfg(not(feature = "thread-api"))]
        {
            if this.res.is_none() {
                // 在目标状态锁内检查退出并登记 Waker，避免退出通知与登记交错。
                let guard = this._task.state_lock_manual();
                if **guard == taskctx::TaskState::Exited {
                    drop(ManuallyDrop::into_inner(guard));
                    Poll::Ready(Some(this._task.get_exit_code() as i32))
                } else {
                    this._task.join(_cx.waker().clone());
                    drop(ManuallyDrop::into_inner(guard));
                    Poll::Pending
                }
            } else {
                Poll::Ready(this.res.take())
            }
        }
    }
}

impl Deref for JoinFuture {
    type Target = Option<i32>;

    fn deref(&self) -> &Self::Target {
        &self.res
    }
}
