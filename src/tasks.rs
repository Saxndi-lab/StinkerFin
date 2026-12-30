//! Background work: a small thread pool and `Load`, a value that arrives later.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, OnceLock};

const WORKERS: usize = 8;

type Job = Box<dyn FnOnce() + Send>;

fn pool() -> &'static Sender<Job> {
    static POOL: OnceLock<Sender<Job>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..WORKERS {
            let rx = rx.clone();
            std::thread::Builder::new()
                .name(format!("worker-{i}"))
                .spawn(move || {
                    loop {
                        let job = rx.lock().unwrap().recv();
                        match job {
                            // One that goes wrong must not take the worker with it.
                            Ok(job) => drop(catch_unwind(AssertUnwindSafe(job))),
                            Err(_) => return,
                        }
                    }
                })
                .expect("spawn worker");
        }
        tx
    })
}

/// Runs `job` on a worker thread.
pub fn spawn(job: impl FnOnce() + Send + 'static) {
    let _ = pool().send(Box::new(job));
}

/// A value loaded in the background. Reloading keeps the old value visible until
/// the new one arrives, so pages never flash empty.
pub struct Load<T> {
    pending: Option<Receiver<Result<T, String>>>,
    /// Lets work that only matters to this value know that it is still wanted.
    _wanted: Option<Arc<()>>,
    pub value: Option<T>,
    pub error: Option<String>,
}

impl<T> Default for Load<T> {
    fn default() -> Self {
        Self { pending: None, _wanted: None, value: None, error: None }
    }
}

impl<T: Send + 'static> Load<T> {
    pub fn start(ctx: &egui::Context, f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Self {
        let mut load = Self::default();
        load.reload(ctx, f);
        load
    }

    pub fn reload(&mut self, ctx: &egui::Context, f: impl FnOnce() -> Result<T, String> + Send + 'static) {
        let (tx, rx) = channel();
        self.pending = Some(rx);
        let ctx = ctx.clone();
        spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
    }

    /// Like `reload`, for something that is only looked up. If this is dropped or reloaded
    /// while it still waits for its turn, it is left out, so that others get theirs sooner.
    pub fn look_up(&mut self, ctx: &egui::Context, f: impl FnOnce() -> Result<T, String> + Send + 'static) {
        let wanted = Arc::new(());
        let still = Arc::downgrade(&wanted);
        self._wanted = Some(wanted);
        self.reload(ctx, move || if still.strong_count() > 0 { f() } else { Err("Not wanted anymore".into()) });
    }

    /// Picks up a finished result. Returns true when something just arrived.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.pending else { return false };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err("Something went wrong while loading".into()),
        };
        self.pending = None;
        match result {
            Ok(v) => {
                self.value = Some(v);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        true
    }

    pub fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    pub fn is_idle(&self) -> bool {
        self.pending.is_none() && self.value.is_none() && self.error.is_none()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    #[test]
    fn work_that_goes_wrong_costs_no_worker() {
        let ctx = egui::Context::default();
        // More than there are workers.
        let mut broken: Vec<Load<()>> = (0..WORKERS * 2).map(|_| Load::start(&ctx, || panic!("on purpose"))).collect();
        for load in &mut broken {
            while !load.poll() {
                std::thread::yield_now();
            }
            assert!(load.error.is_some());
        }
        let mut fine = Load::start(&ctx, || Ok(1));
        while !fine.poll() {
            std::thread::yield_now();
        }
        assert_eq!(fine.value, Some(1));
    }

    #[test]
    fn what_nobody_waits_for_is_left_out() {
        static RUNS: AtomicU32 = AtomicU32::new(0);
        let ctx = egui::Context::default();
        let count = || Ok(RUNS.fetch_add(1, Ordering::Relaxed));
        // Keeps every worker busy, so the rest has to wait.
        let gate = Arc::new(Barrier::new(WORKERS + 1));
        for _ in 0..WORKERS {
            let gate = gate.clone();
            spawn(move || {
                gate.wait();
            });
        }
        let mut dropped = Load::default();
        dropped.look_up(&ctx, count);
        drop(dropped);
        let mut again = Load::default();
        again.look_up(&ctx, count);
        again.look_up(&ctx, count);
        gate.wait();
        while !again.poll() {
            std::thread::yield_now();
        }
        assert_eq!((again.value, again.error), (Some(0), None));
        assert_eq!(RUNS.load(Ordering::Relaxed), 1);
    }
}
