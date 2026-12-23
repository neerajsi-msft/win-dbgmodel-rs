use std::cell::RefCell;
use std::future::{poll_fn, Future};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use windows::Win32::Foundation::E_ILLEGAL_METHOD_CALL;

use crate::{Cursor, Error, Host};

/// Builds a lazy cursor from an async block, without an executor.
///
/// Each [`Cursor::advance`] runs until the next [`Yielder::yield_value`],
/// completion, or error. Helpers can be async, but suspending without yielding
/// an item is an error: only the debugger's next request resumes the block.
/// Dropping the cursor drops the suspended block.
///
/// The future must own its state. Use [`ObjectRef::into_session`](crate::ObjectRef::into_session)
/// for debugger objects needed across yields, not a borrowed host or cell guard.
///
/// ```
/// use dbgmodel::{coroutine, Cursor, Error, ObjectRef};
///
/// fn ids(process: ObjectRef<'_>) -> Result<impl Cursor<Item = u64>, Error> {
///     let threads = process.get_key("Threads")?.into_session();
///     Ok(coroutine(move |mut co| async move {
///         for thread in threads.iter()? {
///             co.yield_value(thread?.get_key("Id")?.unbox()?).await;
///         }
///         Ok(())
///     }))
/// }
/// ```
pub fn coroutine<T: 'static, F>(body: impl FnOnce(Yielder<T>) -> F) -> impl Cursor<Item = T>
where
    F: Future<Output = Result<(), Error>> + 'static,
{
    let slot = Rc::new(RefCell::new(Step::Idle));
    let future = body(Yielder {
        slot: Rc::clone(&slot),
    });
    Coroutine {
        slot,
        future: Some(Box::pin(future)),
        waker: Waker::from(Arc::new(Noop)),
    }
}

/// The producer side of a [`coroutine`].
pub struct Yielder<T> {
    slot: Rc<RefCell<Step<T>>>,
}

impl<T> Yielder<T> {
    /// Publishes one item and suspends until the cursor is advanced again.
    pub async fn yield_value(&mut self, value: T) {
        if !matches!(self.slot.replace(Step::Yielded(value)), Step::Running) {
            // A second publication in one step invalidates the entire step.
            self.slot.replace(Step::Idle);
        }
        poll_fn(|_| {
            // A helper may poll us again before the driver has taken the item.
            if matches!(*self.slot.borrow(), Step::Running) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }
}

enum Step<T> {
    Idle,
    Running,
    Yielded(T),
}

struct Coroutine<T, F> {
    slot: Rc<RefCell<Step<T>>>,
    future: Option<Pin<Box<F>>>,
    waker: Waker,
}

impl<T, F: Future<Output = Result<(), Error>>> Cursor for Coroutine<T, F> {
    type Item = T;

    fn advance(&mut self, _host: &Host) -> Result<Option<T>, Error> {
        let Some(mut future) = self.future.take() else {
            return Ok(None);
        };
        self.slot.replace(Step::Running);
        let result = future.as_mut().poll(&mut Context::from_waker(&self.waker));
        match (result, self.slot.replace(Step::Idle)) {
            (Poll::Pending, Step::Yielded(item)) => {
                self.future = Some(future);
                Ok(Some(item))
            }
            (Poll::Ready(result), Step::Running) => result.map(|()| None),
            _ => Err(Error::new(
                E_ILLEGAL_METHOD_CALL,
                "a coroutine must suspend only at yield_value",
            )),
        }
    }
}

// Waker::noop requires Rust 1.85.
struct Noop;

impl Wake for Noop {
    fn wake(self: Arc<Self>) {}
}
