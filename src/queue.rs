//! The container's queue, between the HTTP door and the loop.
//!
//! [`QUEUE`] is what the two sides share: the `/enqueue` handler
//! appends the proxy's batch — however many messages the proxy joined
//! into it — and answers at once, and the loop takes everything
//! waiting at its seams as ONE user turn, each message's user parts
//! under its own key. The `/enqueue`'s `204` is the messages'
//! delivery: nothing waits on the loop, and nothing withdraws a
//! message once accepted. A true global, because the container runs
//! one loop at a time — the door enforces that — and one run has one
//! queue: [`Queue::open`] makes it the next run's, and every close
//! names the run it belongs to, so a close that arrives late cannot
//! touch the run that came after.
//!
//! [`DECISIONS`] is the same queue, of structured decisions: what the
//! proxy hands a run that a decision started, taken at that run's
//! seams. Each run has one of the two open, and the other closed, so
//! an item of the other kind is refused `closed` and waits, at the
//! proxy, for the run to end.

use diverge_sdk::container_proxy::inside::agent::run::request::Message;
use diverge_sdk::shared::containers::structured_decisions::Decision;
use tokio::sync::Mutex;

/// The queue of chat messages.
pub static QUEUE: Queue<Message> = Queue::new();

/// The queue of structured decisions.
pub static DECISIONS: Queue<Decision> = Queue::new();

/// An `/enqueue` after the run closed: refused, `409`
/// `{"kind":"closed"}`, nothing accepted — the proxy keeps the batch
/// and starts the next run on it.
pub struct Closed;

/// The queue itself: a [`Mutex`] around the messages waiting, the
/// closed flag and the run's number, and nothing else. Every
/// operation is a few pushes and takes — nothing awaits while
/// holding the lock, and nothing awaits the loop at all.
pub struct Queue<T> {
    state: Mutex<State<T>>,
}

/// What the lock protects.
struct State<T> {
    /// The messages accepted and not yet taken, in the order they
    /// were enqueued.
    messages: Vec<T>,
    /// Whether the run is over. A closed queue takes nothing and
    /// holds nothing: enqueues are refused [`Closed`] at once.
    ///
    /// The flag is only ever set INSIDE the same critical section
    /// that proves the queue empty — [`Queue::take_or_close`] — or
    /// that empties it — [`Queue::close`]. That is what makes "an
    /// accepted message no loop will take" impossible on the graceful
    /// path: there is no instant between the loop's last look and the
    /// closing in which one could land. Closed to begin with: no run,
    /// no queue.
    closed: bool,
    /// Which run the queue is: counted up by [`Queue::open`], and
    /// quoted by every [`Queue::close`], so a close spawned by a run
    /// that has ended — [`CloseOnDrop`] cannot await, so its close
    /// runs later — is a no-op once the next run has opened.
    generation: u64,
}

impl<T> Queue<T> {
    /// A queue, closed: no run, no queue.
    pub const fn new() -> Self {
        Queue {
            state: Mutex::const_new(State {
                messages: Vec::new(),
                closed: true,
                generation: 0,
            }),
        }
    }

    /// The next run's queue: open, and one generation on. Called by
    /// the run before anything of it can fail, so that everything
    /// enqueued from here on is this run's to take.
    pub async fn open(&self) -> u64 {
        let mut state = self.state.lock().await;
        state.closed = false;
        state.generation += 1;
        state.generation
    }

    /// Accept the batch, behind whatever already waits — or
    /// [`Closed`], the run over, and nothing accepted.
    pub async fn enqueue(&self, messages: Vec<T>) -> Result<(), Closed> {
        let mut state = self.state.lock().await;
        if state.closed {
            return Err(Closed);
        }
        state.messages.extend(messages);
        Ok(())
    }

    /// Take everything waiting — the tool seam's drain — or `None`
    /// when nothing does. The queue stays open.
    pub async fn take(&self) -> Option<Vec<T>> {
        let mut state = self.state.lock().await;
        if state.messages.is_empty() {
            return None;
        }
        Some(std::mem::take(&mut state.messages))
    }

    /// The loop's LAST look: take everything waiting, or — finding
    /// nothing — close the queue in the same breath.
    ///
    /// One critical section for both, and that is the whole point.
    /// The loop only falls out when this returns empty, and by then
    /// the closed flag is already set under the same lock hold that
    /// proved the emptiness — an enqueue arriving a nanosecond later
    /// finds the queue closed and is refused honestly, instead of
    /// being accepted by a loop that has already decided to end.
    pub async fn take_or_close(&self) -> Option<Vec<T>> {
        let mut state = self.state.lock().await;
        if state.messages.is_empty() {
            state.closed = true;
            return None;
        }
        Some(std::mem::take(&mut state.messages))
    }

    /// The run is over, however it got that way: the queue is closed
    /// and emptied — what it accepted and no loop took ends with the
    /// run — and everything that arrives after is refused, until the
    /// next run opens. A close naming a run that is not the current
    /// one is a close that arrived late, and does nothing: the queue
    /// it meant to close is already gone.
    pub async fn close(&self, generation: u64) {
        let mut state = self.state.lock().await;
        if state.generation != generation {
            return;
        }
        state.closed = true;
        state.messages.clear();
    }
}

/// Closes its queue when dropped — the run it was made for, and no
/// other.
///
/// The loop holds one so that EVERY way its stream ends — the
/// graceful close already done by
/// [`take_or_close`](Queue::take_or_close), an error yielded, or the
/// consumer dropping the stream mid-run — leaves the queue closed, so
/// the next `/enqueue` is refused rather than accepted by nothing.
/// [`Drop`] cannot await, so the closing rides a spawned task; the
/// graceful path makes it a no-op, and so does a next run that opened
/// before the task ran, because the close carries this run's number.
pub struct CloseOnDrop<T: Send + Sync + 'static>(pub &'static Queue<T>, pub u64);

impl<T: Send + Sync + 'static> Drop for CloseOnDrop<T> {
    fn drop(&mut self) {
        tokio::spawn(self.0.close(self.1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Closed until opened; open, it takes and hands over in order; the
    /// last look on an empty queue closes it; and a close quoting an
    /// older run does nothing.
    #[tokio::test]
    async fn a_queue_is_one_runs() {
        let queue: Queue<u8> = Queue::new();
        assert!(queue.enqueue(vec![1]).await.is_err());
        let first = queue.open().await;
        assert!(queue.enqueue(vec![1, 2]).await.is_ok());
        assert!(queue.enqueue(vec![3]).await.is_ok());
        assert_eq!(queue.take().await, Some(vec![1, 2, 3]));
        assert_eq!(queue.take().await, None);
        assert_eq!(queue.take_or_close().await, None);
        assert!(queue.enqueue(vec![4]).await.is_err());
        let second = queue.open().await;
        queue.close(first).await;
        assert!(queue.enqueue(vec![5]).await.is_ok());
        queue.close(second).await;
        assert!(queue.enqueue(vec![6]).await.is_err());
    }
}
