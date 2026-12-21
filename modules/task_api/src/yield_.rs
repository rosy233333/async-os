use core::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};
use kernel_guard::{BaseGuard, NoPreemptIrqSave};

pub struct YieldFuture {
    #[cfg(not(feature = "thread-api"))]
    inner: libvsched2::YieldFuture,
}

impl YieldFuture {
    /// 保留原有构造签名；调度器接口自身处理 IRQ 保存，不再使用该值。
    pub fn new(_irq_state: <NoPreemptIrqSave as BaseGuard>::State) -> Self {
        Self {
            #[cfg(not(feature = "thread-api"))]
            inner: libvsched2::YieldFuture::new(),
        }
    }
}

impl Future for YieldFuture {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        #[cfg(feature = "thread-api")]
        return Poll::Ready(());
        #[cfg(not(feature = "thread-api"))]
        {
            let this = self.get_mut();
            unsafe { libvsched2::yield_poll(&mut this.inner as *mut _, _cx) }
        }
    }
}

impl core::fmt::Debug for YieldFuture {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("YieldFuture")
    }
}
