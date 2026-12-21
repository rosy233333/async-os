use alloc::sync::Arc;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
use kernel_guard::{BaseGuard, NoPreemptIrqSave};
use spinlock::SpinNoIrq;
#[cfg(feature = "thread-api")]
use task_api::{block_current, current_task};
use task_api::{cancel_alarm, set_alarm_wakeup, WaitTaskList, WaitWakerNode};

#[cfg(feature = "irq")]
use axhal::time::{current_time, TimeValue};

pub struct WaitQueue {
    // Support queue lock by external caller,use SpinNoIrq
    // Arceos SpinNoirq current implementation implies irq_save,
    // so it can be nested
    // use linked list has good performance
    queue: SpinNoIrq<WaitTaskList>,
}

impl WaitQueue {
    /// Creates an empty wait queue.
    pub const fn new() -> Self {
        Self {
            queue: SpinNoIrq::new(WaitTaskList::new()),
        }
    }

    /// 当前任务进入阻塞状态，将 cx 注册到等待队列中
    pub fn wait<'a>(&'a self) -> WaitFuture<'a> {
        #[cfg(feature = "thread-api")]
        {
            use kernel_guard::{BaseGuard, NoPreemptIrqSave};

            let waker = current_task().scheduler_waker();
            let waker_node = Arc::new(WaitWakerNode::new(waker));
            let state = NoPreemptIrqSave::acquire();
            self.queue.lock().prepare_to_wait(waker_node.clone());
            block_current();
            NoPreemptIrqSave::release(state);
            self.queue.lock().remove(&waker_node);
        }
        WaitFuture {
            _wq: self,
            _flag: false,
            _irq_state: Default::default(),
        }
    }

    /// 当前任务等待某个条件成功
    ///
    /// 为了避免丢失唤醒，需要两次检查条件。
    ///
    /// 具体逻辑见[此流程图](https://github.com/rosy233333/weekly-progress/blob/dev/26.7.13~26.7.19/%E4%BB%BB%E5%8A%A1%E5%8F%8A%E5%85%B6%E7%8A%B6%E6%80%81%E5%8F%98%E5%8C%96%E6%B5%81%E7%A8%8B%E5%9B%BE.png)。
    pub fn wait_until<'a, F>(&'a self, _condition: F) -> WaitUntilFuture<'a, F>
    where
        F: Fn() -> bool + Unpin,
    {
        #[cfg(feature = "thread-api")]
        {
            let waker = current_task().scheduler_waker();
            let waker_node = Arc::new(WaitWakerNode::new(waker));
            loop {
                if _condition() {
                    break;
                }
                // 每个等待周期重新准备调度器 Waker；同一任务对象可复用其数据指针。
                let _ = current_task().scheduler_waker();
                let state = NoPreemptIrqSave::acquire();
                self.queue.lock().prepare_to_wait(waker_node.clone());
                if _condition() {
                    if let Some(_) = self.queue.lock().remove(&waker_node) {
                        NoPreemptIrqSave::release(state);
                        return WaitUntilFuture {
                            _wq: self,
                            _condition,
                            _irq_state: None,
                        };
                    }
                }
                block_current();
                NoPreemptIrqSave::release(state);
            }
            self.queue.lock().remove(&waker_node);
        }
        WaitUntilFuture {
            _wq: self,
            _condition,
            _irq_state: None,
        }
    }

    /// 当前任务等待，直到 deadline
    /// 参数使用 deadline，如果使用 Duration，则会导致每次进入这个函数都会重新计算 deadline
    /// 从而导致一直无法唤醒
    ///
    /// 计时器队列不会丢失唤醒，即使注册的deadline早于当下，也会在下次时钟中断时唤醒。
    #[cfg(feature = "irq")]
    pub fn wait_timeout<'a>(&'a self, _deadline: TimeValue) -> WaitTimeoutFuture<'a> {
        #[cfg(feature = "thread-api")]
        {
            let waker = current_task().scheduler_waker();
            let waker_node = Arc::new(WaitWakerNode::new(waker.clone()));
            let state = NoPreemptIrqSave::acquire();
            self.queue.lock().prepare_to_wait(waker_node.clone());
            set_alarm_wakeup(_deadline, waker.clone());
            block_current();
            NoPreemptIrqSave::release(state);

            cancel_alarm(&waker);
            self.queue.lock().remove(&waker_node);
            return WaitTimeoutFuture {
                res: Some(current_time() >= _deadline),
                _wq: self,
                _deadline,
                _flag: false,
                _irq_state: Default::default(),
            };
        }
        #[cfg(not(feature = "thread-api"))]
        WaitTimeoutFuture {
            res: None,
            _wq: self,
            _deadline,
            _flag: false,
            _irq_state: Default::default(),
        }
    }

    /// 当前任务等待条件满足或者到达deadline
    ///     
    /// 为了避免丢失唤醒，需要两次检查条件。
    ///
    /// 具体逻辑见[此流程图](https://github.com/rosy233333/weekly-progress/blob/dev/26.7.13~26.7.19/%E4%BB%BB%E5%8A%A1%E5%8F%8A%E5%85%B6%E7%8A%B6%E6%80%81%E5%8F%98%E5%8C%96%E6%B5%81%E7%A8%8B%E5%9B%BE.png)。
    #[cfg(feature = "irq")]
    pub fn wait_timeout_until<'a, F>(
        &'a self,
        _deadline: TimeValue,
        _condition: F,
    ) -> WaitTimeoutUntilFuture<'a, F>
    where
        F: Fn() -> bool + Unpin,
    {
        #[cfg(feature = "thread-api")]
        {
            let waker = current_task().scheduler_waker();
            let waker_node = Arc::new(WaitWakerNode::new(waker.clone()));
            let mut timeout = false;
            loop {
                if _condition() {
                    break;
                }
                let _ = current_task().scheduler_waker();
                let state = NoPreemptIrqSave::acquire();
                self.queue.lock().prepare_to_wait(waker_node.clone());
                set_alarm_wakeup(_deadline, waker.clone());
                if _condition() {
                    if let Some(_) = self.queue.lock().remove(&waker_node) {
                        NoPreemptIrqSave::release(state);

                        cancel_alarm(&waker);
                        if current_time() >= _deadline {
                            timeout = true;
                            break;
                        }

                        return WaitTimeoutUntilFuture {
                            _wq: self,
                            _deadline,
                            _condition,
                            res: Some(timeout),
                            _irq_state: None,
                        };
                    }
                }

                block_current();
                NoPreemptIrqSave::release(state);

                cancel_alarm(&waker);
                if current_time() >= _deadline {
                    timeout = true;
                    break;
                }
            }

            self.queue.lock().remove(&waker_node);
            return WaitTimeoutUntilFuture {
                _wq: self,
                _deadline,
                _condition,
                res: Some(timeout),
                _irq_state: None,
            };
        }
        #[cfg(not(feature = "thread-api"))]
        WaitTimeoutUntilFuture {
            _wq: self,
            _deadline,
            _condition,
            res: None,
            _irq_state: None,
        }
    }

    /// Wake up the given task in the wait queue.
    pub fn notify_task(&self, waker: &Waker) -> bool {
        self.queue.lock().notify_task(waker)
    }

    /// Wakes up one task in the wait queue, usually the first one.
    pub fn notify_one(&self) -> bool {
        self.queue.lock().notify_one()
    }

    /// Wakes all tasks in the wait queue.
    pub fn notify_all(&self) {
        self.queue.lock().notify_all()
    }
}

pub struct WaitFuture<'a> {
    _wq: &'a WaitQueue,
    _flag: bool,
    _irq_state: <NoPreemptIrqSave as BaseGuard>::State,
}

impl<'a> Future for WaitFuture<'a> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        cfg_if::cfg_if! {
            if #[cfg(feature = "thread-api")] {
                return Poll::Ready(());
            } else if #[cfg(not(feature = "thread-api"))] {
                let waker_node = Arc::new(WaitWakerNode::new(_cx.waker().clone()));
                let Self { _wq, _flag, _irq_state } = self.get_mut();
                if !*_flag {
                    *_irq_state = NoPreemptIrqSave::acquire();
                    *_flag = !*_flag;
                    _wq.queue.lock().prepare_to_wait(waker_node);
                    Poll::Pending
                } else {
                    NoPreemptIrqSave::release(*_irq_state);
                    _wq.queue.lock().remove(&waker_node);
                    Poll::Ready(())
                }
            }
        }
    }
}

pub struct WaitUntilFuture<'a, F> {
    _wq: &'a WaitQueue,
    _condition: F,
    _irq_state: Option<<NoPreemptIrqSave as BaseGuard>::State>,
}

impl<'a, F: Fn() -> bool + Unpin> Future for WaitUntilFuture<'a, F> {
    type Output = ();

    /// 为了避免丢失唤醒，需要两次检查条件。
    ///
    /// 具体逻辑见[此流程图](https://github.com/rosy233333/weekly-progress/blob/dev/26.7.13~26.7.19/%E4%BB%BB%E5%8A%A1%E5%8F%8A%E5%85%B6%E7%8A%B6%E6%80%81%E5%8F%98%E5%8C%96%E6%B5%81%E7%A8%8B%E5%9B%BE.png)。
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        cfg_if::cfg_if! {
            if #[cfg(feature = "thread-api")] {
                return Poll::Ready(());
            } else if #[cfg(not(feature = "thread-api"))] {
                let Self { _wq, _condition, _irq_state } = self.get_mut();
                let waker_node = Arc::new(WaitWakerNode::new(_cx.waker().clone()));
                if _condition() {
                    // 该分支有可能在阻塞前进入（开中断状态）或阻塞后进入（关中断状态），
                    // 因此需要判断是否阻塞过来决定是否开中断。
                    if let Some(state) = *_irq_state {
                        NoPreemptIrqSave::release(state);
                    }
                    _wq.queue.lock().remove(&waker_node);
                    Poll::Ready(())
                } else {
                    *_irq_state = Some(NoPreemptIrqSave::acquire());
                    _wq.queue.lock().prepare_to_wait(waker_node.clone());
                    if _condition() {
                        if let Some(_) = _wq.queue.lock().remove(&waker_node) {
                            // 此处暂时缺少了设置任务状态为Running的过程，会导致一些同步问题。
                            // 修改调度器的边界后，就不会发生该问题了。
                            NoPreemptIrqSave::release((*_irq_state).unwrap());
                            return Poll::Ready(());
                        }
                    }
                    Poll::Pending
                }
            }
        }
    }
}

#[cfg(feature = "irq")]
pub struct WaitTimeoutFuture<'a> {
    res: Option<bool>,
    _wq: &'a WaitQueue,
    _deadline: TimeValue,
    _flag: bool,
    _irq_state: <NoPreemptIrqSave as BaseGuard>::State,
}

#[cfg(feature = "irq")]
impl<'a> Future for WaitTimeoutFuture<'a> {
    type Output = bool;

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Self {
            res,
            _wq,
            _deadline,
            _flag,
            _irq_state,
        } = self.get_mut();
        cfg_if::cfg_if! {
            if #[cfg(feature = "thread-api")] {
                assert!(res.is_some());
                return Poll::Ready(res.unwrap());
            } else if #[cfg(not(feature = "thread-api"))] {
                if res.is_some() {
                    // 此处直接返回，不需要关中断或开中断。
                    Poll::Ready(res.unwrap())
                } else {
                    let waker_node = Arc::new(WaitWakerNode::new(_cx.waker().clone()));
                    if !*_flag {
                        *_irq_state = NoPreemptIrqSave::acquire();
                        *_flag = !*_flag;
                        _wq.queue.lock().prepare_to_wait(waker_node);
                        set_alarm_wakeup(*_deadline, _cx.waker().clone());
                        Poll::Pending
                    } else {
                        NoPreemptIrqSave::release(*_irq_state);
                        cancel_alarm(_cx.waker());
                        _wq.queue.lock().remove(&waker_node);
                        Poll::Ready(current_time() >= *_deadline)
                    }
                }
            }
        }
    }
}

#[cfg(feature = "irq")]
pub struct WaitTimeoutUntilFuture<'a, F> {
    res: Option<bool>,
    _wq: &'a WaitQueue,
    _deadline: TimeValue,
    _condition: F,
    _irq_state: Option<<NoPreemptIrqSave as BaseGuard>::State>,
}

#[cfg(feature = "irq")]
impl<'a, F: Fn() -> bool + Unpin> Future for WaitTimeoutUntilFuture<'a, F> {
    type Output = bool;

    /// 为了避免丢失唤醒，需要两次检查条件。
    ///
    /// 具体逻辑见[此流程图](https://github.com/rosy233333/weekly-progress/blob/dev/26.7.13~26.7.19/%E4%BB%BB%E5%8A%A1%E5%8F%8A%E5%85%B6%E7%8A%B6%E6%80%81%E5%8F%98%E5%8C%96%E6%B5%81%E7%A8%8B%E5%9B%BE.png)。
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Self {
            _wq,
            _deadline,
            _condition,
            res,
            _irq_state,
        } = self.get_mut();
        cfg_if::cfg_if! {
            if #[cfg(feature = "thread-api")] {
                assert!(res.is_some());
                return Poll::Ready(res.unwrap());
            } else if #[cfg(not(feature = "thread-api"))] {
                if res.is_some() {
                    // 此处直接返回，不需要关中断或开中断。
                    Poll::Ready(res.unwrap())
                } else {
                    let waker_node = Arc::new(WaitWakerNode::new(_cx.waker().clone()));
                    let current_time = current_time();
                    if _condition() {
                        // 该分支有可能在阻塞前进入（开中断状态）或阻塞后进入（关中断状态），
                        // 因此需要判断是否阻塞过来决定是否开中断。
                        if let Some(state) = *_irq_state {
                            // 阻塞后进入
                            NoPreemptIrqSave::release(state);
                            cancel_alarm(_cx.waker());
                            _wq.queue.lock().remove(&waker_node);
                        }
                        Poll::Ready(current_time >= *_deadline)
                    } else {
                        if current_time >= *_deadline {
                            // 该分支有可能在阻塞前进入（开中断状态）或阻塞后进入（关中断状态），
                            // 因此需要判断是否阻塞过来决定是否开中断。
                            if let Some(state) = *_irq_state {
                                // 阻塞后进入
                                NoPreemptIrqSave::release(state);
                                cancel_alarm(_cx.waker());
                                _wq.queue.lock().remove(&waker_node);
                            }
                            Poll::Ready(true)
                        } else {
                            *_irq_state = Some(NoPreemptIrqSave::acquire());
                            _wq.queue.lock().prepare_to_wait(waker_node.clone());
                            set_alarm_wakeup(*_deadline, _cx.waker().clone());
                            if _condition() {
                                if let Some(_) = _wq.queue.lock().remove(&waker_node) {
                                    // 此处暂时缺少了设置任务状态为Running的过程，会导致一些同步问题。
                                    // 修改调度器的边界后，就不会发生该问题了。
                                    NoPreemptIrqSave::release((*_irq_state).unwrap());
                                    cancel_alarm(_cx.waker());
                                    return Poll::Ready(current_time >= *_deadline);
                                }
                            }
                            Poll::Pending
                        }
                    }
                }
            }
        }
    }
}
