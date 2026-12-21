use core::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

pub struct ExitFuture {
    #[cfg(not(feature = "thread-api"))]
    inner: libvsched2::ExitFuture,
}

impl ExitFuture {
    pub fn new() -> Self {
        Self {
            #[cfg(not(feature = "thread-api"))]
            inner: libvsched2::ExitFuture::new(),
        }
    }
}

impl Future for ExitFuture {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        #[cfg(feature = "thread-api")]
        return Poll::Ready(());
        #[cfg(not(feature = "thread-api"))]
        {
            let this = self.get_mut();
            unsafe { libvsched2::exit_poll(&mut this.inner as *mut _, _cx) }
        }
    }
}

impl core::fmt::Debug for ExitFuture {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("ExitFuture")
    }
}
