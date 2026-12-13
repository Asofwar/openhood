//! Windows transport for the single Mad Catz interface class used by the PC UI.
//! No device path comes from a script or configuration file.
use std::{
    collections::BTreeSet,
    ffi::{c_void, OsString},
    fs::OpenOptions,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
    ptr::{null, null_mut},
    sync::atomic::{AtomicU8, Ordering},
};
use windows_sys::{
    core::GUID,
    Win32::{
        Devices::DeviceAndDriverInstallation::{
            CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW,
            CM_Register_Notification, CM_Unregister_Notification,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_NOTIFY_ACTION,
            CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL,
            CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            CR_BUFFER_SMALL, CR_SUCCESS, HCMNOTIFICATION,
        },
        Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE},
        System::IO::DeviceIoControl,
    },
};

const MAD_CATZ: GUID = GUID::from_u128(0x32b1d46c_04ae_4dfe_9ca2_cd295bb232d7);
const SET_LIGHT: u32 = 0x0022_2bcc;
const ARRIVED: u8 = 1;
const REMOVED: u8 = 2;
static CHANGES: AtomicU8 = AtomicU8::new(0);

/// Keep the notification callback independent of locks, the device list and
/// the DLL's UI thread. That thread handles discovery and replay on its next frame.
unsafe extern "system" fn changed(
    _: HCMNOTIFICATION,
    _: *const c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    let flag = match action {
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL => ARRIVED,
        CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL => REMOVED,
        _ => return 0,
    };
    CHANGES.fetch_or(flag, Ordering::Release);
    0
}

fn interfaces() -> Option<BTreeSet<OsString>> {
    let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
    loop {
        let mut size = 0;
        // SAFETY: Null device ID selects the class. Size is an output in UTF-16 units.
        if unsafe { CM_Get_Device_Interface_List_SizeW(&mut size, &MAD_CATZ, null(), flags) }
            != CR_SUCCESS
        {
            return None;
        }
        if size == 0 {
            return Some(BTreeSet::new());
        }
        let mut list = vec![0u16; size as usize];
        // SAFETY: The vector owns the complete output buffer for this synchronous call.
        match unsafe {
            CM_Get_Device_Interface_ListW(&MAD_CATZ, null(), list.as_mut_ptr(), size, flags)
        } {
            CR_BUFFER_SMALL => continue, // Another interface arrived during enumeration.
            CR_SUCCESS => {
                return Some(
                    list.split(|&c| c == 0)
                        .take_while(|path| !path.is_empty())
                        .map(OsString::from_wide)
                        .collect(),
                )
            }
            _ => return None,
        }
    }
}

pub(super) struct Receiver {
    // Opaque notification token, consumed exactly once in Drop.
    token: Option<usize>,
    interfaces: BTreeSet<OsString>,
}

impl Default for Receiver {
    fn default() -> Self {
        CHANGES.store(0, Ordering::Release);
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: std::mem::size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface.ClassGuid = MAD_CATZ;
        let mut handle = null_mut();
        // SAFETY: The filter and result live through registration. There is
        // no borrowed context, and Drop removes the callback before unloading.
        let status =
            unsafe { CM_Register_Notification(&filter, null(), Some(changed), &mut handle) };
        Self {
            token: (status == CR_SUCCESS).then_some(handle as usize),
            interfaces: interfaces().unwrap_or_default(),
        }
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        if let Some(token) = self.token.take() {
            // SAFETY: This is the token returned for this receiver. The callback
            // never acquires the output lock held here.
            unsafe { CM_Unregister_Notification(token as HCMNOTIFICATION) };
        }
    }
}

impl super::Devices for Receiver {
    fn refresh(&mut self) -> bool {
        let changes = CHANGES.swap(0, Ordering::AcqRel);
        if changes == 0 {
            return false;
        }
        let Some(list) = interfaces() else {
            CHANGES.fetch_or(changes, Ordering::Release);
            return false;
        };
        self.interfaces = list;
        changes & ARRIVED != 0
    }

    fn send(&mut self, report: [u8; 5]) {
        for path in &self.interfaces {
            let Ok(device) = OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
                .open(path)
            else {
                continue;
            };
            let mut returned = 0;
            // SAFETY: One synchronous device request borrows the open handle,
            // the complete five-byte input and the result count, with no output.
            unsafe {
                DeviceIoControl(
                    device.as_raw_handle(),
                    SET_LIGHT,
                    report.as_ptr().cast(),
                    report.len() as u32,
                    null_mut(),
                    0,
                    &mut returned,
                    null_mut(),
                );
            }
        }
    }
}
