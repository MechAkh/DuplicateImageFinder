//! Single-threaded-apartment worker threads owned by this crate.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;
use std::sync::mpsc::{Sender, channel, sync_channel};
use std::thread;

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
};

type Job = Box<dyn FnOnce() + Send>;

/// A thread that initialised COM as an STA and runs jobs one at a time.
pub(crate) struct Sta {
    tx: Sender<Job>,
}

impl Sta {
    fn start(name: &str) -> Result<Sta, String> {
        let (tx, rx) = channel::<Job>();
        let (init_tx, init_rx) = sync_channel::<Result<(), String>>(1);
        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                // SAFETY: called once at the start of this thread, which
                // never uninitialises COM because it lives for the process.
                let hr = unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                };
                if hr.is_err() {
                    let _ = init_tx.send(Err(format!(
                        "CoInitializeEx failed: {}",
                        windows::core::Error::from(hr)
                    )));
                    return;
                }
                let _ = init_tx.send(Ok(()));
                while let Ok(job) = rx.recv() {
                    job();
                }
            })
            .map_err(|e| format!("cannot start the {name} thread: {e}"))?;
        init_rx
            .recv()
            .map_err(|_| format!("the {name} thread ended during start-up"))??;
        Ok(Sta { tx })
    }

    /// Run `f` on this thread and wait for its result. A panic in `f` is
    /// caught and returned as an error; the thread keeps running.
    pub(crate) fn run<R, F>(&self, f: F) -> Result<R, String>
    where
        R: Send + 'static,
        F: FnOnce() -> R + Send + 'static,
    {
        let (rtx, rrx) = channel::<Result<R, String>>();
        let job: Job = Box::new(move || {
            let r = catch_unwind(AssertUnwindSafe(f))
                .map_err(|_| "internal error (panic) in the shell thread".to_owned());
            let _ = rtx.send(r);
        });
        self.tx
            .send(job)
            .map_err(|_| "the shell thread has stopped".to_owned())?;
        rrx.recv()
            .map_err(|_| "the shell thread has stopped".to_owned())?
    }
}

/// The worker for Recycle Bin operations.
pub(crate) fn file_worker() -> Result<&'static Sta, String> {
    static W: OnceLock<Result<Sta, String>> = OnceLock::new();
    W.get_or_init(|| Sta::start("dupshell-fileop"))
        .as_ref()
        .map_err(Clone::clone)
}

/// The worker for reveal and open, so they never wait behind a long
/// recycle or restore.
pub(crate) fn ui_worker() -> Result<&'static Sta, String> {
    static W: OnceLock<Result<Sta, String>> = OnceLock::new();
    W.get_or_init(|| Sta::start("dupshell-ui"))
        .as_ref()
        .map_err(Clone::clone)
}
