//! Single-instance guard backed by a per-session Win32 Named Mutex.

use std::io;

/// Returns the per-session Named Mutex identifier used to prevent duplicate servers.
pub fn mutex_name_for_session(session_id: u32) -> String {
    format!(r"Local\HallelujahIME-Win-Server-{session_id}")
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    type Handle = *mut c_void;
    type Bool = i32;
    type Dword = u32;

    const ERROR_ALREADY_EXISTS: Dword = 183;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *mut c_void,
            b_initial_owner: Bool,
            lp_name: *const u16,
        ) -> Handle;
        fn GetLastError() -> Dword;
        fn CloseHandle(h_object: Handle) -> Bool;
    }

    /// RAII ownership guard for the per-session Named Mutex.
    pub struct SingleInstanceGuard {
        handle: Handle,
        name: String,
    }

    // Win32 mutex handles can be closed safely from any thread when dropped.
    unsafe impl Send for SingleInstanceGuard {}

    impl SingleInstanceGuard {
        /// Attempts to acquire the named mutex for `session_id`.
        ///
        /// Returns `Ok(None)` if another server instance already holds it.
        pub fn acquire_for_session(session_id: u32) -> io::Result<Option<Self>> {
            Self::acquire_named(&mutex_name_for_session(session_id))
        }

        /// Attempts to acquire the mutex using the current Windows session ID.
        pub fn acquire_current_session() -> io::Result<Option<Self>> {
            let session_id = hallelujah_protocol::current_session_id()
                .map_err(|err| io::Error::other(err.to_string()))?;
            Self::acquire_for_session(session_id)
        }

        /// Attempts to acquire an arbitrary named mutex.
        pub fn acquire_named(name: &str) -> io::Result<Option<Self>> {
            let mut wide: Vec<u16> = std::ffi::OsStr::new(name).encode_wide().collect();
            wide.push(0);

            let handle = unsafe { CreateMutexW(ptr::null_mut(), 0, wide.as_ptr()) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }

            let err = unsafe { GetLastError() };
            if err == ERROR_ALREADY_EXISTS {
                unsafe {
                    CloseHandle(handle);
                }
                return Ok(None);
            }

            Ok(Some(Self {
                handle,
                name: name.to_owned(),
            }))
        }

        /// Returns the acquired mutex name.
        pub fn name(&self) -> &str {
            &self.name
        }
    }

    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if !self.handle.is_null() {
                unsafe {
                    CloseHandle(self.handle);
                }
                self.handle = ptr::null_mut();
            }
        }
    }
}

#[cfg(windows)]
pub use imp::SingleInstanceGuard;

#[cfg(not(windows))]
pub struct SingleInstanceGuard {
    name: String,
}

#[cfg(not(windows))]
impl SingleInstanceGuard {
    pub fn acquire_for_session(session_id: u32) -> io::Result<Option<Self>> {
        Ok(Some(Self {
            name: mutex_name_for_session(session_id),
        }))
    }

    pub fn acquire_current_session() -> io::Result<Option<Self>> {
        Self::acquire_for_session(0)
    }

    pub fn acquire_named(name: &str) -> io::Result<Option<Self>> {
        Ok(Some(Self {
            name: name.to_owned(),
        }))
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn rejects_duplicate_instance_and_releases_on_drop() {
        let name = format!(r"Local\HallelujahIME-Win-Test-Mutex-{}", std::process::id());
        let first = SingleInstanceGuard::acquire_named(&name)
            .expect("first acquire should not error")
            .expect("first acquire should succeed");
        assert_eq!(first.name(), name);

        let second =
            SingleInstanceGuard::acquire_named(&name).expect("second acquire should not error");
        assert!(second.is_none(), "duplicate acquire must return None");

        drop(first);

        let third = SingleInstanceGuard::acquire_named(&name)
            .expect("re-acquire should not error")
            .expect("re-acquire after drop should succeed");
        assert_eq!(third.name(), name);
    }
}
