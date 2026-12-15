use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr;
use winapi::shared::minwindef::FALSE;
use winapi::shared::winerror::ERROR_ALREADY_EXISTS;
use winapi::um::{errhandlingapi::GetLastError, synchapi::CreateMutexW};

/// Keep the handle open for the lifetime of this role in the Windows session.
/// No mutex ownership is needed: creation itself is atomic.
pub fn claim(role: &str) -> io::Result<Option<OwnedHandle>> {
    let name: Vec<u16> = format!("Local\\TKHuang.BrightnessSync.{role}\0")
        .encode_utf16()
        .collect();
    // SAFETY: name is NUL-terminated. A successful call returns one owned handle.
    unsafe {
        let handle = CreateMutexW(ptr::null_mut(), FALSE, name.as_ptr());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = OwnedHandle::from_raw_handle(handle.cast());
        Ok((!exists).then_some(handle))
    }
}

#[test]
fn duplicate_is_rejected_until_original_exits() {
    let role = format!("test.{}", std::process::id());
    let first = claim(&role).unwrap().unwrap();
    assert!(claim(&role).unwrap().is_none());
    let _settings = claim(&format!("{role}.settings")).unwrap().unwrap();
    drop(first);
    assert!(claim(&role).unwrap().is_some());
}
