//! Looks after starting. Without a console, an app that fails early just isn't there, so this
//! writes down how far it came, shows what went wrong, and leaves out whatever could be the
//! reason when the start before failed.

use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use crate::config::data_dir;

/// After this long, a start has worked.
const ENOUGH: Duration = Duration::from_secs(6);

static SAFE: AtomicBool = AtomicBool::new(false);
static LOG: Mutex<Option<(std::fs::File, Instant)>> = Mutex::new(None);

/// Is there while the app starts, and stays if that goes wrong.
fn marker() -> PathBuf {
    data_dir().join("starting")
}

fn log_file() -> PathBuf {
    data_dir().join("start.txt")
}

fn crash_file() -> PathBuf {
    data_dir().join("crash.txt")
}

/// Whether the start before failed, so that this one does without what isn't needed.
pub fn is_safe() -> bool {
    SAFE.load(Relaxed)
}

pub fn begin() {
    let _ = std::fs::create_dir_all(data_dir());
    let failed = marker().exists();
    SAFE.store(failed, Relaxed);
    if failed {
        // What happened then is worth more than what happens now.
        let _ = std::fs::rename(log_file(), data_dir().join("failed-start.txt"));
    }
    let _ = std::fs::write(marker(), "");
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) =
        std::fs::File::create(log_file()).ok().map(|file| (file, Instant::now()));
    note(&format!("{} {}{}", crate::APP_NAME, env!("CARGO_PKG_VERSION"), if failed { ", safe" } else { "" }));
    std::panic::set_hook(Box::new(|info| {
        let text = info.to_string();
        eprintln!("{text}");
        note(&format!("{text}\n{}", std::backtrace::Backtrace::force_capture()));
        // The others only end their own work.
        if std::thread::current().name() == Some("main") {
            tell(&text);
        }
    }));
    #[cfg(windows)]
    crash::watch();
}

/// Writes down a step.
pub fn note(step: &str) {
    // Never waits, because a crash can come from anywhere.
    let mut log = match LOG.try_lock() {
        Ok(log) => log,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(_) => return,
    };
    if let Some((file, since)) = log.as_mut() {
        let _ = writeln!(file, "{:6.2} {step}", since.elapsed().as_secs_f32());
    }
}

/// Call this with each frame, to see when the start is over.
pub fn check() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if DONE.load(Relaxed) {
        return;
    }
    let log = LOG.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|l| l.1.elapsed());
    if log.is_none_or(|time| time > ENOUGH) {
        DONE.store(true, Relaxed);
        note("Started");
        end();
    }
}

/// The start worked, or the user has closed the app before it was over.
pub fn end() {
    let _ = std::fs::remove_file(marker());
}

/// Is there while frames are being made, the hardest work for the graphics card and its driver.
fn frames_marker() -> PathBuf {
    data_dir().join("making-frames")
}

/// Call this when making frames starts and ends.
pub fn frames(on: bool) {
    let _ = if on { std::fs::write(frames_marker(), "") } else { std::fs::remove_file(frames_marker()) };
}

/// Notes that no more frames are being made once the player has closed.
pub struct NoFrames;

impl Drop for NoFrames {
    fn drop(&mut self) {
        frames(false);
    }
}

/// Whether the app ended in the middle of making frames. Only says so once.
pub fn frames_failed() -> bool {
    std::fs::remove_file(frames_marker()).is_ok()
}

/// Saves the log, because the next start writes a new one.
fn keep() {
    let _ = std::fs::copy(log_file(), crash_file());
}

/// Shows why the app can't go on.
pub fn tell(why: &str) {
    note(why);
    keep();
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_SETFOREGROUND, MessageBoxW};
        // Drivers can say a lot, which is for the log.
        let short = why.char_indices().nth(200).map_or(why.to_owned(), |(end, _)| format!("{}…", &why[..end]));
        let text = format!(
            "{} had to close.\n\n{short}\n\nStart it again, and it leaves out what could be the reason. \
             The details are in\n{}",
            crate::APP_NAME,
            crash_file().display()
        );
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        // On a thread of its own, because the main one may be in the middle of a message.
        let _ = std::thread::spawn(move || {
            let (text, title) = (wide(&text), wide(crate::APP_NAME));
            // SAFETY: both texts end with 0 and outlive the call.
            unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR | MB_SETFOREGROUND) };
        })
        .join();
    }
}

#[cfg(windows)]
mod crash {
    //! For crashes outside of Rust, such as in a driver.
    use windows_sys::Win32::Foundation::MAX_PATH;
    use windows_sys::Win32::System::Diagnostics::Debug::{
        CONTEXT, EXCEPTION_POINTERS, RtlLookupFunctionEntry, RtlVirtualUnwind, SetUnhandledExceptionFilter,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
        GetModuleHandleExW,
    };

    pub fn watch() {
        // SAFETY: the filter has the right type and stays there.
        unsafe { SetUnhandledExceptionFilter(Some(filter)) };
    }

    /// The library an address is in, and how far from its start.
    fn place(at: u64) -> String {
        let mut module = std::ptr::null_mut();
        let flags = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        let mut name = [0u16; MAX_PATH as usize];
        // SAFETY: the address only serves to find its module, and the length is that of the buffer.
        let length = unsafe {
            if GetModuleHandleExW(flags, at as *const u16, &mut module) == 0 {
                return format!("no library at {at:X}");
            }
            GetModuleFileNameW(module, name.as_mut_ptr(), MAX_PATH)
        };
        // Without the folders, which can have the user's name in them.
        let name = String::from_utf16_lossy(&name[..length as usize]);
        let name = name.rsplit('\\').next().unwrap_or_default();
        format!("{name} at {:X}", at.wrapping_sub(module as u64))
    }

    /// Writes down which functions led to the crash.
    ///
    /// # Safety
    /// The context has to be that of the thread this runs on.
    unsafe fn trail(mut context: CONTEXT) {
        for _ in 0..40 {
            let at = context.Rip;
            if at == 0 {
                break;
            }
            super::note(&format!("  {}", place(at)));
            // SAFETY: the way Windows documents to go from a function to its caller. The stack is
            // the current thread's, below what this function uses.
            unsafe {
                let mut base = 0;
                let entry = RtlLookupFunctionEntry(at, &mut base, std::ptr::null_mut());
                if entry.is_null() {
                    // Such a function leaves the stack as it is. An address of 0 was called otherwise.
                    context.Rip = *(context.Rsp as *const u64);
                    context.Rsp += 8;
                    continue;
                }
                let (mut data, mut frame) = (std::ptr::null_mut(), 0);
                RtlVirtualUnwind(0, base, at, entry, &mut context, &mut data, &mut frame, std::ptr::null_mut());
            }
        }
    }

    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        // SAFETY: Windows passes a valid record and context.
        let (code, at, context) = unsafe {
            let record = &*(*info).ExceptionRecord;
            (record.ExceptionCode as u32, record.ExceptionAddress as u64, *(*info).ContextRecord)
        };
        let text = format!("Error {code:08X} in {}", place(at));
        // First, in case the rest fails.
        super::note(&text);
        super::keep();
        // SAFETY: Windows calls this on the thread that crashed.
        unsafe { trail(context) };
        super::tell(&text);
        1 // Ends the app without Windows' own window.
    }
}
