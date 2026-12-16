//! Local test controller. The native side only hands text to the script API.
use std::io::{self, Read};

#[cfg(native_stubs)]
use std::{
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicI32, Ordering},
        Mutex,
    },
};

#[cfg(native_stubs)]
static FAILURE: AtomicI32 = AtomicI32::new(0);

#[cfg(native_stubs)]
pub(crate) fn failure(code: i32) {
    FAILURE.store(code, Ordering::Release);
}

/// The host reads this at the end of the managed session, never mid-frame.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_automation_exit_code_v1() -> i32 {
    FAILURE.load(Ordering::Acquire)
}

#[cfg(native_stubs)]
struct Channel {
    listener: TcpListener,
    client: Option<TcpStream>,
    pending: Vec<u8>,
}

#[cfg(native_stubs)]
static CHANNEL: Mutex<Option<Channel>> = Mutex::new(None);

#[cfg(native_stubs)]
impl Channel {
    fn open() -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 4112))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            client: None,
            pending: Vec::new(),
        })
    }

    fn connected(&mut self) -> io::Result<bool> {
        if self.client.is_some() {
            return Ok(true);
        }
        match self.listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(true)?;
                self.client = Some(stream);
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn next(&mut self) -> Option<String> {
        if !self.connected().ok()? {
            return None;
        }
        match receive(self.client.as_mut()?, &mut self.pending) {
            Ok(result) => result,
            Err(_) => {
                self.client.take();
                self.pending.clear();
                None
            }
        }
    }
}

#[cfg(native_stubs)]
pub(crate) fn enable() -> i8 {
    let Ok(mut state) = CHANNEL.lock() else {
        return 0;
    };
    if state.is_none() {
        match Channel::open() {
            Ok(channel) => *state = Some(channel),
            Err(error) => {
                eprintln!("Cannot open local automation listener: {error}");
                return 0;
            }
        }
    }
    let Some(channel) = state.as_mut() else {
        return 0;
    };
    i8::from(wait_for_client(|| channel.connected(), std::thread::sleep))
}

fn wait_for_client(
    mut accept: impl FnMut() -> io::Result<bool>,
    mut wait: impl FnMut(std::time::Duration),
) -> bool {
    for attempt in 0..=10 {
        match accept() {
            Ok(true) => return true,
            Ok(false) if attempt < 10 => wait(std::time::Duration::from_secs(1)),
            _ => break,
        }
    }
    false
}

#[cfg(native_stubs)]
pub(crate) fn next_script() -> *mut std::ffi::c_void {
    let text = CHANNEL
        .lock()
        .ok()
        .and_then(|mut state| state.as_mut()?.next());
    crate::resources::game_paths::native_path(text.map(|s| s.encode_utf16().collect()))
}

fn receive(reader: &mut impl Read, pending: &mut Vec<u8>) -> io::Result<Option<String>> {
    if !pending.contains(&0) {
        let mut block = [0; 1024];
        let remaining = block.len().saturating_sub(pending.len());
        match reader.read(&mut block[..remaining]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => pending.extend_from_slice(&block[..n]),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    let terminator = pending.iter().position(|b| *b == 0);
    let end = terminator.unwrap_or(pending.len());
    if terminator.is_none() {
        if let Err(e) = std::str::from_utf8(pending) {
            if e.error_len().is_none() && pending.len() < 1024 {
                return Ok(None);
            }
        }
    }
    let text = String::from_utf8_lossy(&pending[..end]).into_owned();
    pending.drain(..end + usize::from(terminator.is_some()));
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enabling_waits_at_most_ten_seconds_without_delaying_an_existing_connection() {
        let mut elapsed = std::time::Duration::ZERO;
        assert!(wait_for_client(|| Ok(true), |d| elapsed += d));
        assert!(elapsed.is_zero());
        assert!(!wait_for_client(|| Ok(false), |d| elapsed += d));
        assert_eq!(elapsed, std::time::Duration::from_secs(10));
    }

    #[test]
    fn script_reader_retains_split_utf8_and_separates_terminated_commands() {
        let mut remainder = Vec::new();
        let bytes = "кадр\0next\0".as_bytes();
        let mut input = &bytes[..3];
        assert_eq!(receive(&mut input, &mut remainder).unwrap(), None);
        let mut input = &bytes[3..];
        assert_eq!(
            receive(&mut input, &mut remainder).unwrap().as_deref(),
            Some("кадр")
        );
        assert_eq!(
            receive(&mut input, &mut remainder).unwrap().as_deref(),
            Some("next")
        );
        assert_eq!(
            receive(&mut input, &mut remainder).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn reads_a_single_bounded_chunk_without_requiring_a_delimiter() {
        let bytes = [b'x'; 1031];
        let mut input = &bytes[..];
        let mut remainder = Vec::new();
        assert_eq!(
            receive(&mut input, &mut remainder).unwrap().unwrap().len(),
            1024
        );
        assert_eq!(input.len(), 7);
    }
}
