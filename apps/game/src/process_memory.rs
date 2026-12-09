//! Memory counters for the current process.

#![cfg_attr(windows, allow(unsafe_code))]

use std::io;

#[derive(serde::Serialize)]
pub(crate) struct ProcessMemory {
    pub(crate) private_commit_bytes: usize,
    pub(crate) working_set_bytes: usize,
    pub(crate) peak_working_set_bytes: usize,
}

impl ProcessMemory {
    #[cfg(windows)]
    pub(crate) fn sample() -> io::Result<Self> {
        use std::mem::size_of;

        use windows_sys::Win32::System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::GetCurrentProcess,
        };

        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: size,
            ..Default::default()
        };
        // The API accepts an EX buffer when given its full size. The current-process
        // pseudo-handle is valid for the call and does not need to be closed.
        let result = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                std::ptr::from_mut(&mut counters).cast(),
                size,
            )
        };
        if result == 0 {
            return Err(io::Error::last_os_error());
        }

        Ok(Self {
            private_commit_bytes: counters.PrivateUsage,
            working_set_bytes: counters.WorkingSetSize,
            peak_working_set_bytes: counters.PeakWorkingSetSize,
        })
    }

    #[cfg(not(windows))]
    pub(crate) fn sample() -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "process memory sampling requires Windows",
        ))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::ProcessMemory;

    #[test]
    fn samples_current_process_memory() -> std::io::Result<()> {
        let memory = ProcessMemory::sample()?;
        assert!(memory.private_commit_bytes > 0);
        assert!(memory.working_set_bytes > 0);
        assert!(memory.peak_working_set_bytes >= memory.working_set_bytes);
        Ok(())
    }
}
