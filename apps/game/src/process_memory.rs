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
        Self::sample_with(Self::read_counters)
    }

    #[cfg(windows)]
    fn sample_with(mut read: impl FnMut() -> io::Result<Self>) -> io::Result<Self> {
        // During page faults a successful Windows query can pair the previous
        // peak with a larger current size. Keep all fields from one valid read.
        let mut retries = 2;
        loop {
            let sample = read()?;
            if sample.peak_working_set_bytes >= sample.working_set_bytes {
                return Ok(sample);
            }
            if retries == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "working set exceeds peak after repeated Windows queries (current {} bytes, peak {} bytes)",
                        sample.working_set_bytes, sample.peak_working_set_bytes
                    ),
                ));
            }
            retries -= 1;
        }
    }

    #[cfg(windows)]
    fn read_counters() -> io::Result<Self> {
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
    use std::io;

    fn counters(commit: usize, current: usize, peak: usize) -> ProcessMemory {
        ProcessMemory {
            private_commit_bytes: commit,
            working_set_bytes: current,
            peak_working_set_bytes: peak,
        }
    }

    #[test]
    fn retries_the_entire_sample_when_the_working_set_outpaces_the_peak() -> io::Result<()> {
        let mut reads = [counters(10, 9, 8), counters(12, 7, 11)].into_iter();
        let memory = ProcessMemory::sample_with(|| Ok(reads.next().expect("extra query")))?;
        assert_eq!(memory.private_commit_bytes, 12);
        assert_eq!(memory.working_set_bytes, 7);
        assert_eq!(memory.peak_working_set_bytes, 11);
        Ok(())
    }

    #[test]
    fn rejects_persistently_inconsistent_samples() {
        let mut attempts = 0;
        let result = ProcessMemory::sample_with(|| {
            attempts += 1;
            assert!(attempts <= 3);
            Ok(counters(10, 9, 8))
        });
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::InvalidData));
        assert_eq!(attempts, 3);
    }

    #[test]
    fn returns_the_windows_error_immediately() {
        let mut attempts = 0;
        let result = ProcessMemory::sample_with(|| {
            attempts += 1;
            Err(io::Error::from_raw_os_error(5))
        });
        assert!(matches!(result, Err(error) if error.raw_os_error() == Some(5)));
        assert_eq!(attempts, 1);
    }

    #[test]
    fn samples_current_process_memory() -> std::io::Result<()> {
        let memory = ProcessMemory::sample()?;
        assert!(memory.private_commit_bytes > 0);
        assert!(memory.working_set_bytes > 0);
        assert!(memory.peak_working_set_bytes >= memory.working_set_bytes);
        Ok(())
    }
}
