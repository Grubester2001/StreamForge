//! A fixed pool of worker threads for the ad blocker's blocking requests.
//!
//! Twitch's player asks for a playlist about every 2 seconds per stream.
//! Starting an OS thread for each of those is wasteful, and lets a burst of
//! requests start an unbounded number of threads. Instead, a few named
//! threads take jobs from one queue.
//!
//! The work is blocking network I/O, not computation, so `rayon` (sized for
//! CPU cores, and unhappy with jobs that block) is the wrong tool, and an
//! async runtime would be a large dependency for a handful of requests.

use crossbeam_channel::{Receiver, Sender};
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::thread;

/// A unit of work. `Box<dyn FnOnce() + Send>` is "any closure that can be
/// called once and moved to another thread", stored on the heap.
type Job = Box<dyn FnOnce() + Send + 'static>;

/// Runs jobs on a fixed set of background threads.
///
/// Dropping the pool closes the queue; each worker finishes its current job
/// and exits.
#[derive(Debug)]
pub struct WorkerPool {
    jobs: Sender<Job>,
}

impl WorkerPool {
    /// Start `workers` threads named `<name>-0`, `<name>-1`, ...
    ///
    /// # Arguments
    ///
    /// * `name` - Thread name prefix (shown in debuggers and crash reports).
    /// * `workers` - Number of threads; at least 1 is started.
    ///
    /// # Returns
    ///
    /// The running pool.
    ///
    /// # Errors
    ///
    /// Returns the OS error if a thread cannot be started.
    pub fn new(name: &str, workers: usize) -> io::Result<Self> {
        // Unbounded: the player itself limits how many requests are in
        // flight, and a full queue would have to drop a playlist request.
        let (jobs, queue) = crossbeam_channel::unbounded::<Job>();
        for index in 0..workers.max(1) {
            let queue = queue.clone();
            thread::Builder::new()
                .name(format!("{name}-{index}"))
                .spawn(move || run_jobs(&queue))?;
        }
        Ok(Self { jobs })
    }

    /// Queue `job` to run on the next free worker.
    ///
    /// # Arguments
    ///
    /// * `job` - The closure to run. A panic inside it is logged and does
    ///   not stop the worker.
    pub fn execute(&self, job: impl FnOnce() + Send + 'static) {
        // Sending only fails once every worker has exited, which cannot
        // happen while the pool exists: workers survive panicking jobs.
        if self.jobs.send(Box::new(job)).is_err() {
            log::error!(target: "twitch-adblock", "worker pool is gone; request dropped");
        }
    }
}

/// A worker's loop: run jobs until the pool is dropped.
fn run_jobs(queue: &Receiver<Job>) {
    // Iterating a Receiver blocks for the next job and ends when every
    // Sender (here: the pool) has been dropped.
    for job in queue {
        // `catch_unwind` turns a panic into an `Err`, like `try/except`
        // around the job. `AssertUnwindSafe` tells the compiler we accept
        // that the job's own state may be half-updated after a panic.
        if panic::catch_unwind(AssertUnwindSafe(job)).is_err() {
            log::error!(target: "twitch-adblock", "a background request panicked");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn runs_jobs_on_named_workers() {
        let pool = WorkerPool::new("test-pool", 2).expect("start pool");
        let (done, finished) = crossbeam_channel::unbounded();
        for _ in 0..8 {
            let done = done.clone();
            pool.execute(move || {
                let name = thread::current().name().map(str::to_owned);
                done.send(name).expect("report");
            });
        }
        for _ in 0..8 {
            let name = finished
                .recv_timeout(Duration::from_secs(5))
                .expect("job ran");
            assert!(name.is_some_and(|n| n.starts_with("test-pool-")));
        }
    }

    #[test]
    fn survives_a_panicking_job() {
        let pool = WorkerPool::new("test-panic", 1).expect("start pool");
        let (done, finished) = crossbeam_channel::unbounded();
        pool.execute(|| panic!("boom"));
        pool.execute(move || done.send(()).expect("report"));
        // The only worker ran the panicking job and is still alive.
        assert!(finished.recv_timeout(Duration::from_secs(5)).is_ok());
    }
}
