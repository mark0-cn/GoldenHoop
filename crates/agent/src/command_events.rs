use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chrono::Utc;
use goldenhoop_protocol::{EventKind, ExecutionEvent};
use serde_json::Value;
use tokio::sync::{Mutex, MutexGuard, oneshot};
use tokio::time::Instant;
use uuid::Uuid;

const FIRST_READ_GRACE: Duration = Duration::from_millis(40);
const SILENT_COMMAND_COOLDOWN: Duration = Duration::from_millis(200);

// Shared by all jobs in one agent. No reader queues behind another job's grace.
pub(crate) struct FirstReadBudget(Mutex<Instant>);

impl Default for FirstReadBudget {
    fn default() -> Self {
        Self(Mutex::new(Instant::now()))
    }
}

impl FirstReadBudget {
    fn try_wait(&self, now: Instant) -> Option<MutexGuard<'_, Instant>> {
        self.0.try_lock().ok().filter(|deadline| **deadline <= now)
    }
}

pub(crate) struct CommandEvents {
    id: Uuid,
    buffer: Mutex<Buffer>,
}

struct Buffer {
    next: u64,
    events: VecDeque<(ExecutionEvent, usize)>,
    first_command_read: bool,
    waiter: Option<oneshot::Sender<()>>,
}

impl CommandEvents {
    pub(crate) fn new(id: Uuid, interactive: bool) -> Self {
        Self {
            id,
            buffer: Mutex::new(Buffer {
                next: 1,
                events: VecDeque::new(),
                first_command_read: !interactive,
                waiter: None,
            }),
        }
    }

    pub(crate) async fn push(&self, kind: EventKind, data: Value, buffered: &AtomicUsize) {
        let size = data.to_string().len() + 256;
        let mut buf = self.buffer.lock().await;
        let event = ExecutionEvent {
            sequence: buf.next,
            execution_id: self.id,
            timestamp: Utc::now(),
            kind,
            data,
        };
        buf.next += 1;
        buf.events.push_back((event, size));
        buffered.fetch_add(size, Ordering::Relaxed);
        if kind != EventKind::Started
            && let Some(waiter) = buf.waiter.take()
        {
            let _ = waiter.send(());
        }
    }

    pub(crate) async fn read(
        &self,
        after: u64,
        buffered: &AtomicUsize,
        budget: &FirstReadBudget,
    ) -> Vec<ExecutionEvent> {
        let mut buf = self.buffer.lock().await;
        // Only the worker's committed cursor releases bytes; waiting does not acknowledge them.
        while buf.events.front().is_some_and(|(e, _)| e.sequence <= after) {
            if let Some((_, size)) = buf.events.pop_front() {
                buffered.fetch_sub(size, Ordering::Relaxed);
            }
        }
        if std::mem::take(&mut buf.first_command_read)
            && after == 0
            && buf.events.len() == 1
            && buf
                .events
                .front()
                .is_some_and(|(e, _)| e.kind == EventKind::Started)
            && let Some(mut next_wait) = budget.try_wait(Instant::now())
        {
            // A short command can return output or completion in this same RPC. Register
            // while holding the event lock so even an immediate exit wakes this read.
            let (tx, rx) = oneshot::channel();
            buf.waiter = Some(tx);
            drop(buf);
            let timed_out = tokio::time::timeout(FIRST_READ_GRACE, rx).await.is_err();
            buf = self.buffer.lock().await;
            // A producer takes the waiter when it appends data. An event racing
            // the timer therefore does not charge the sandbox a silent timeout.
            let still_silent = buf.waiter.take().is_some();
            if timed_out && still_silent {
                *next_wait = Instant::now() + SILENT_COMMAND_COOLDOWN;
            }
        }
        buf.events
            .iter()
            .take(256)
            .map(|(e, _)| e.clone())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};

    fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
        future.poll(&mut Context::from_waker(Waker::noop()))
    }

    fn kinds(batch: Vec<ExecutionEvent>) -> Vec<EventKind> {
        batch.into_iter().map(|event| event.kind).collect()
    }

    #[tokio::test]
    async fn first_output_or_exit_wakes_initial_read_without_acknowledging() {
        use EventKind::*;
        // All five commands share an agent: waking for data never charges the next one.
        let budget = FirstReadBudget::default();
        for next in [Stdout, Stderr, Diagnostic, OutputTruncated, Completed] {
            let id = Uuid::new_v4();
            let events = CommandEvents::new(id, false);
            let bytes = AtomicUsize::new(0);
            events.push(Started, Value::Null, &bytes).await;
            let mut read = std::pin::pin!(events.read(0, &bytes, &budget));
            assert!(poll_once(read.as_mut()).is_pending());
            events.push(next, Value::Null, &bytes).await;
            let Poll::Ready(batch) = poll_once(read.as_mut()) else {
                panic!("first data did not wake the read")
            };
            assert!(batch.iter().all(|event| event.execution_id == id));
            assert_eq!(kinds(batch), [Started, next]);
            assert!(bytes.load(Ordering::Relaxed) > 0);
            assert_eq!(
                kinds(events.read(0, &bytes, &budget).await),
                [Started, next]
            );
            assert_eq!(kinds(events.read(1, &bytes, &budget).await), [next]);
            assert!(events.read(2, &bytes, &budget).await.is_empty());
            assert_eq!(bytes.load(Ordering::Relaxed), 0);
        }
    }

    #[tokio::test]
    async fn silent_commands_share_one_wait_then_cool_down() {
        let budget = FirstReadBudget::default();
        let events = CommandEvents::new(Uuid::new_v4(), false);
        let bytes = AtomicUsize::new(0);
        events.push(EventKind::Started, Value::Null, &bytes).await;
        let mut first = std::pin::pin!(events.read(0, &bytes, &budget));
        assert!(poll_once(first.as_mut()).is_pending());
        let concurrent = CommandEvents::new(Uuid::new_v4(), false);
        concurrent
            .push(EventKind::Started, Value::Null, &bytes)
            .await;
        let Poll::Ready(batch) = poll_once(std::pin::pin!(concurrent.read(0, &bytes, &budget)))
        else {
            panic!("another command queued behind the silent command")
        };
        assert_eq!(kinds(batch), [EventKind::Started]);
        let before_timeout = Instant::now();
        let batch = tokio::time::timeout(Duration::from_secs(2), first)
            .await
            .unwrap();
        assert_eq!(kinds(batch), [EventKind::Started]);
        let until = *budget.0.try_lock().unwrap();
        assert!(until >= before_timeout + SILENT_COMMAND_COOLDOWN);
        // Check the exact boundary without assuming how promptly CI resumes the task.
        assert!(budget.try_wait(until - Duration::from_nanos(1)).is_none());
        assert!(budget.try_wait(until).is_some());
        assert!(poll_once(std::pin::pin!(events.read(0, &bytes, &budget))).is_ready());
    }

    #[tokio::test]
    async fn pending_interactive_buffered_and_cursor_reads_are_immediate() {
        use EventKind::*;
        let budget = FirstReadBudget::default();
        let bytes = AtomicUsize::new(0);
        for (interactive, initial, after) in [
            (false, vec![], 0),
            (true, vec![Started], 0),
            (false, vec![Started, Stdout], 0),
            (false, vec![Started, Completed], 0),
            (false, vec![Started], 1),
        ] {
            let events = CommandEvents::new(Uuid::new_v4(), interactive);
            for &kind in &initial {
                events.push(kind, Value::Null, &bytes).await;
            }
            let Poll::Ready(batch) = poll_once(std::pin::pin!(events.read(after, &bytes, &budget)))
            else {
                panic!("unexpected wait for {initial:?}, cursor {after}")
            };
            assert_eq!(kinds(batch), initial[after as usize..]);
            if initial.is_empty() {
                events.push(Started, Value::Null, &bytes).await;
                assert!(poll_once(std::pin::pin!(events.read(0, &bytes, &budget))).is_ready());
            }
        }
    }
}
