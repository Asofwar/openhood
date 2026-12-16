//! Borrow a managed Delegate exposed as a COM interface by the original
//! P/Invoke. Only the runtime that owns the object resolves that interface.
use std::{ffi::c_void, ptr, sync::OnceLock};

type Acquire = extern "system" fn(u32, *mut c_void) -> *mut c_void;
type Release = extern "system" fn(u32, *mut c_void);
static BRIDGE: OnceLock<(Acquire, Release)> = OnceLock::new();

/// Both callbacks are rooted by the managed host for the life of the process.
#[no_mangle]
pub extern "system" fn oh_enable_delegate_tokens_v1(
    acquire: Option<Acquire>,
    release: Option<Release>,
) -> i32 {
    let (Some(acquire), Some(release)) = (acquire, release) else {
        return 0;
    };
    i32::from(BRIDGE.set((acquire, release)).is_ok())
}

#[derive(Clone, Copy)]
#[repr(u32)]
enum Kind {
    Reference = 0,
    Placement = 1,
}

// The lease cannot move to another thread. A native call may copy the
// delegate into its own managed registry, never the temporary token.
struct Lease {
    kind: Kind,
    value: *mut c_void,
    release: Option<Release>,
}

impl Lease {
    unsafe fn acquire(
        kind: Kind,
        interface: *mut c_void,
        bridge: Option<&(Acquire, Release)>,
    ) -> Option<Self> {
        if interface.is_null() {
            return Some(Self {
                kind,
                value: ptr::null_mut(),
                release: None,
            });
        }
        let &(acquire, release) = bridge?;
        let value = acquire(kind as u32, interface);
        if value.is_null() {
            return None;
        }
        Some(Self {
            kind,
            value,
            release: Some(release),
        })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(release) = self.release {
            release(self.kind as u32, self.value);
        }
    }
}

/// A temporary OpaqueReferenceMarshaler handle for existing managed sinks.
pub(crate) struct Token(Lease);

impl Token {
    /// # Safety
    /// The caller lends a live managed COM interface or null for this call.
    pub(crate) unsafe fn borrow(interface: *mut c_void) -> Option<Self> {
        // SAFETY: The registered bridge resolves the caller's interface synchronously.
        unsafe { Lease::acquire(Kind::Reference, interface, BRIDGE.get()) }.map(Self)
    }

    pub(crate) fn get(&self) -> usize {
        self.0.value as usize
    }
}

/// A descriptor carrying a managed four-float placement validator.
pub(crate) struct Placement(Lease);

impl Placement {
    /// # Safety
    /// The original placement import lends a live delegate interface or null.
    pub(crate) unsafe fn borrow(interface: *mut c_void) -> Option<Self> {
        // SAFETY: The managed PlacementValidator binds and checks the signature.
        unsafe { Lease::acquire(Kind::Placement, interface, BRIDGE.get()) }.map(Self)
    }

    pub(crate) fn get(&self) -> *mut c_void {
        self.0.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn only_the_temporary_result_is_released_once() {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        static ROOT: u8 = 0;
        extern "system" fn acquire(kind: u32, _: *mut c_void) -> *mut c_void {
            if kind == Kind::Reference as u32 {
                ptr::addr_of!(ROOT).cast_mut().cast()
            } else {
                ptr::null_mut()
            }
        }
        extern "system" fn release(kind: u32, root: *mut c_void) {
            if kind == Kind::Reference as u32 && root == ptr::addr_of!(ROOT).cast_mut().cast() {
                COUNT.fetch_add(1, Ordering::Relaxed);
            }
        }
        let mut input = 0u8;
        let interface = ptr::from_mut(&mut input).cast::<c_void>();
        let bridge: (Acquire, Release) = (acquire, release);
        // SAFETY: The synthetic callbacks accept a borrowed byte and never dereference it.
        unsafe {
            let empty = Lease::acquire(Kind::Reference, ptr::null_mut(), None).unwrap();
            assert!(empty.value.is_null());
            assert!(Lease::acquire(Kind::Placement, interface, Some(&bridge)).is_none());
            let lease = Lease::acquire(Kind::Reference, interface, Some(&bridge)).unwrap();
            assert_ne!(lease.value, interface);
            assert_eq!(COUNT.load(Ordering::Relaxed), 0);
        }
        assert_eq!(COUNT.load(Ordering::Relaxed), 1);
    }
}
