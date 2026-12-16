//! @ref LLP 0029#3.5 — overlap ordinary page faults with sustained writes
//! when the JIT CLI has ruled out large pages on a fragmented host.
use super::Cage;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

const CHUNK: u32 = 1024 * 1024;

#[derive(Default)]
pub(super) struct Worker {
    active: Option<Box<Task>>,
    disabled: bool,
    resume: bool,
}

struct Task {
    origin: u32,
    end: u32,
    send: SyncSender<usize>,
    handle: JoinHandle<()>,
}

impl Task {
    fn start(origin: u32) -> std::io::Result<Box<Self>> {
        let (send, receive) = sync_channel::<usize>(1);
        let handle = thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(move || {
                while let Ok(address) = receive.recv() {
                    // SAFETY: request_pages bounds each aligned extent inside the mapping.
                    // The cage joins us before release or unmap. The kernel populates
                    // private pages without changing contents, even if a store raced it.
                    unsafe {
                        libc::madvise(
                            address as *mut libc::c_void,
                            CHUNK as usize,
                            libc::MADV_POPULATE_WRITE,
                        );
                    }
                }
            })?;
        Ok(Box::new(Self {
            origin,
            end: origin,
            send,
            handle,
        }))
    }
}

impl Worker {
    pub(super) fn finish(&mut self) -> Option<(u32, u32)> {
        let task = self.active.take()?;
        drop(task.send);
        let _ = task.handle.join();
        Some((task.origin, task.end))
    }
}

impl Cage {
    /// @ref LLP 0029#3.5 — drain the source queue before evacuation. The
    /// destination can start a new queue without losing the source tail.
    pub(crate) fn finish_promotion(&self, start: u32, end: u32) -> u32 {
        let mut worker = self.worker.borrow_mut();
        let tail = worker.finish().filter(|&(origin, _)| origin == start);
        worker.resume = tail.is_some();
        tail.map_or(end, |(_, until)| end.max(until))
    }

    pub(super) fn request_pages(
        &self,
        old_start: u32,
        start: u32,
        limit: u32,
        left: usize,
    ) -> bool {
        let limit = limit.min(self.len() as u32);
        let mut worker = self.worker.borrow_mut();
        if worker.disabled {
            return false;
        }
        if worker.active.is_none() {
            if !worker.resume && start.saturating_sub(old_start) < 32 * CHUNK {
                return false;
            }
            if limit.saturating_sub(start) < CHUNK || left < CHUNK as usize {
                return false;
            }
            if std::env::var_os("IBEX_GC_NO_PAGE_WORKER").is_none()
                && thread::available_parallelism().is_ok_and(|n| n.get() > 1)
            {
                worker.active = Task::start(old_start).ok();
            }
        }
        let Some(task) = worker.active.as_mut() else {
            worker.disabled = true;
            return false;
        };
        if task.origin != old_start {
            return false;
        }
        // Never get more than two chunks ahead. On a full channel the
        // allocator can resume ordinary batch population at the frontier.
        let next = start.max(task.end);
        if next - start <= CHUNK
            && let Some(stop) = next.checked_add(CHUNK)
            && stop <= limit
            && (stop - start) as usize <= left
            && task
                .send
                .try_send(self.base_ptr() as usize + next as usize)
                .is_ok()
        {
            task.end = stop;
        }
        start < task.end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn only_accepted_requests_inside_both_limits_advance_the_frontier() {
        let cage = Cage::reserve(4 * CHUNK as usize).unwrap();
        let base = cage.base_ptr() as usize;
        let size = CHUNK as usize;
        let (send, receive) = sync_channel(1);
        // Keep the receiver here so the queue stays full until we drain it.
        cage.worker.borrow_mut().active = Some(Box::new(Task {
            origin: 0,
            end: 0,
            send,
            handle: thread::spawn(|| {}),
        }));
        let limit = 4 * CHUNK;
        assert!(!cage.request_pages(0, CHUNK, limit, size - 1));
        assert!(!cage.request_pages(0, CHUNK, 2 * CHUNK - 1, size));
        assert!(!cage.request_pages(0, limit, u32::MAX, size));
        assert!(!cage.request_pages(CHUNK, CHUNK, limit, size));
        assert!(receive.try_recv().is_err());

        assert!(cage.request_pages(0, CHUNK, 2 * CHUNK, size));
        assert!(!cage.request_pages(0, 2 * CHUNK, limit, size));
        assert_eq!(receive.try_recv(), Ok(base + size));
        assert!(cage.request_pages(0, CHUNK, limit, 2 * size - 1));
        assert!(receive.try_recv().is_err());
        assert!(cage.request_pages(0, CHUNK, limit, 2 * size));
        assert_eq!(receive.try_recv(), Ok(base + 2 * size));
        assert!(cage.request_pages(0, CHUNK, limit, 3 * size));
        assert!(receive.try_recv().is_err());
        assert_eq!(cage.worker.borrow_mut().finish(), Some((0, 3 * CHUNK)));
    }

    #[test]
    fn population_preserves_writes_and_flip_includes_the_queued_tail() {
        let cage = Cage::reserve(4 * CHUNK as usize).unwrap();
        let size = CHUNK as usize;
        for origin in [0, 2 * CHUNK] {
            cage.worker.borrow_mut().active = Some(Task::start(origin).unwrap());
            // SAFETY: the two sentinel bytes lie within this live chunk.
            let (first, last) = unsafe {
                let first = cage.base_ptr().add(origin as usize);
                (first, first.add(size - 1))
            };
            unsafe { first.write(11) };
            assert!(cage.request_pages(origin, origin, origin + CHUNK, size));
            unsafe { last.write(12) };
            assert_eq!(
                cage.worker.borrow_mut().finish(),
                Some((origin, origin + CHUNK))
            );
            assert_eq!(unsafe { (first.read(), last.read()) }, (11, 12));

            cage.worker.borrow_mut().active = Some(Task::start(origin).unwrap());
            assert!(cage.request_pages(origin, origin, origin + CHUNK, size));
            assert_eq!(cage.finish_promotion(origin, origin + 4096), origin + CHUNK);
            assert!(cage.worker.borrow().active.is_none());
            assert!(cage.worker.borrow().resume);
            assert_eq!(unsafe { (first.read(), last.read()) }, (11, 12));
        }
    }

    #[test]
    fn early_restart_requires_a_worker_in_the_previous_semispace() {
        let cage = Cage::reserve(8 * CHUNK as usize).unwrap();
        let size = CHUNK as usize;
        assert!(!cage.request_pages(0, 2 * CHUNK, 4 * CHUNK, size));
        cage.worker.borrow_mut().active = Some(Task::start(4 * CHUNK).unwrap());
        assert!(cage.request_pages(4 * CHUNK, 6 * CHUNK, 8 * CHUNK, size));
        assert_eq!(cage.finish_promotion(0, CHUNK), CHUNK);
        assert!(!cage.worker.borrow().resume);
        cage.worker.borrow_mut().active = Some(Task::start(0).unwrap());
        assert_eq!(cage.finish_promotion(0, 4 * CHUNK), 4 * CHUNK);
        assert!(cage.worker.borrow().resume);
        assert_eq!(cage.finish_promotion(4 * CHUNK, 5 * CHUNK), 5 * CHUNK);
        assert!(!cage.worker.borrow().resume);
    }

    #[test]
    fn dropping_the_mapping_joins_the_receiver() {
        let cage = Cage::reserve(4 * CHUNK as usize).unwrap();
        let (send, receive) = sync_channel(1);
        let (done, joined) = mpsc::channel();
        cage.worker.borrow_mut().active = Some(Box::new(Task {
            origin: 0,
            end: 0,
            send,
            handle: thread::spawn(move || {
                assert!(receive.recv().is_err());
                done.send(()).unwrap();
            }),
        }));
        drop(cage);
        assert_eq!(joined.try_recv(), Ok(()));
    }
}
