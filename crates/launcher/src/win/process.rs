//! Process helpers on Windows: kill-on-close jobs (processes ending with their owner, as
//! `PR_SET_PDEATHSIG` on Linux) and the launcher's stop event (SIGTERM's role: the GUI asks a
//! running launcher to stop the game and clean up).

use std::os::windows::io::AsRawHandle;
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject};

/// A job whose processes end when it is closed (dropped, or its owner ends).
pub struct Job(HANDLE);

// the handle is only used through thread-safe kernel calls
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    pub fn new() -> std::io::Result<Job> {
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as *const _, std::mem::size_of_val(&info) as u32);
            Ok(Job(job))
        }
    }

    /// `child` (and the processes it starts from now on) in the job.
    pub fn adopt(&self, child: &Child) -> bool {
        unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) != 0 }
    }

    /// Ends every process of the job.
    pub fn terminate(&self) {
        unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn stop_event_name(pid: u32) -> Vec<u16> {
    format!("Local\\wal-launcher-stop-{pid}\0").encode_utf16().collect()
}

/// Sets `flag` when this launcher's stop event is signalled ([`request_stop`]).
pub fn watch_stop(flag: Arc<AtomicBool>) {
    let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, stop_event_name(std::process::id()).as_ptr()) };
    if event.is_null() {
        eprintln!("launcher: no stop event: {}", std::io::Error::last_os_error());
        return;
    }
    let event = event as usize;
    std::thread::spawn(move || {
        unsafe { WaitForSingleObject(event as HANDLE, INFINITE) };
        flag.store(true, Ordering::SeqCst);
    });
}

/// Asks the launcher of process `pid` to stop its game (false: no such launcher).
pub fn request_stop(pid: u32) -> bool {
    unsafe {
        let event = OpenEventW(EVENT_MODIFY_STATE, 0, stop_event_name(pid).as_ptr());
        if event.is_null() {
            return false;
        }
        let ok = SetEvent(event) != 0;
        CloseHandle(event);
        ok
    }
}
