//! Windows Named Pipe server and client with AppContainer SDDL security and strict timeouts.
//!
//! Security descriptor mirrors `PIMELauncher/PipeSecurity.cpp`:
//! - Denies remote/network access (`NU`)
//! - Allows `LocalSystem` (`SY`), `Administrators` (`BA`), `ALL APPLICATION PACKAGES` (`AC`),
//!   and the current logon SID
//! - Sets Low Mandatory Integrity Level (`S:(ML;;NWNR;;;LW)`) so UWP/AppContainer/Protected Mode
//!   hosts can connect without elevating privileges.

use crate::codec::{
    decode_header, decode_request, decode_response, encode_request, encode_response,
};
use crate::types::{
    session_pipe_path, PipeRequest, PipeResponse, ProtocolError, FRAME_HEADER_LEN,
    IPC_DEFAULT_TIMEOUT_MS,
};

/// Returns the Named Pipe path for the given Windows session ID.
pub fn pipe_name_for_session(session_id: u32) -> String {
    session_pipe_path(session_id)
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use std::time::{Duration, Instant};

    type Handle = *mut c_void;
    type Bool = i32;
    type Dword = u32;

    const INVALID_HANDLE_VALUE: Handle = (-1isize) as Handle;
    const FALSE: Bool = 0;
    const TRUE: Bool = 1;

    const GENERIC_READ: Dword = 0x8000_0000;
    const GENERIC_WRITE: Dword = 0x4000_0000;
    const OPEN_EXISTING: Dword = 3;
    const FILE_FLAG_OVERLAPPED: Dword = 0x4000_0000;
    const PIPE_ACCESS_DUPLEX: Dword = 0x0000_0003;
    const PIPE_TYPE_BYTE: Dword = 0x0000_0000;
    const PIPE_READMODE_BYTE: Dword = 0x0000_0000;
    const PIPE_WAIT: Dword = 0x0000_0000;
    const PIPE_REJECT_REMOTE_CLIENTS: Dword = 0x0000_0008;
    const PIPE_UNLIMITED_INSTANCES: Dword = 255;

    const TOKEN_QUERY: Dword = 0x0008;
    const TOKEN_GROUPS_INFO_CLASS: Dword = 2;
    const SE_GROUP_LOGON_ID: Dword = 0xC000_0000;
    const SE_KERNEL_OBJECT: Dword = 6;
    const OWNER_SECURITY_INFORMATION: Dword = 0x0000_0001;
    const GROUP_SECURITY_INFORMATION: Dword = 0x0000_0002;
    const SDDL_REVISION_1: Dword = 1;

    const ERROR_SUCCESS: Dword = 0;
    const ERROR_INSUFFICIENT_BUFFER: Dword = 122;
    const ERROR_SEM_TIMEOUT: Dword = 121;
    const ERROR_PIPE_BUSY: Dword = 231;
    const ERROR_PIPE_CONNECTED: Dword = 535;
    const ERROR_OPERATION_ABORTED: Dword = 995;
    const ERROR_IO_PENDING: Dword = 997;

    const WAIT_OBJECT_0: Dword = 0;
    const WAIT_TIMEOUT: Dword = 258;
    const INFINITE: Dword = 0xFFFF_FFFF;

    #[repr(C)]
    struct SecurityAttributes {
        n_length: Dword,
        lp_security_descriptor: *mut c_void,
        b_inherit_handle: Bool,
    }

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: Dword,
        offset_high: Dword,
        h_event: Handle,
    }

    impl Overlapped {
        const fn with_event(event: Handle) -> Self {
            Self {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event: event,
            }
        }
    }

    #[repr(C)]
    struct SidAndAttributes {
        sid: *mut c_void,
        attributes: Dword,
    }

    #[repr(C)]
    struct TokenGroups {
        group_count: Dword,
        groups: [SidAndAttributes; 1],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> Handle;
        fn GetCurrentProcessId() -> Dword;
        fn ProcessIdToSessionId(dw_process_id: Dword, p_session_id: *mut Dword) -> Bool;
        fn GetLastError() -> Dword;
        fn CloseHandle(h_object: Handle) -> Bool;
        fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
        fn CreateEventW(
            lp_event_attributes: *mut SecurityAttributes,
            b_manual_reset: Bool,
            b_initial_state: Bool,
            lp_name: *const u16,
        ) -> Handle;
        fn WaitForSingleObject(h_handle: Handle, dw_milliseconds: Dword) -> Dword;
        fn CancelIoEx(h_file: Handle, lp_overlapped: *mut Overlapped) -> Bool;
        fn GetOverlappedResult(
            h_file: Handle,
            lp_overlapped: *mut Overlapped,
            lp_number_of_bytes_transferred: *mut Dword,
            b_wait: Bool,
        ) -> Bool;
        fn CreateNamedPipeW(
            lp_name: *const u16,
            dw_open_mode: Dword,
            dw_pipe_mode: Dword,
            n_max_instances: Dword,
            n_out_buffer_size: Dword,
            n_in_buffer_size: Dword,
            n_default_time_out: Dword,
            lp_security_attributes: *mut SecurityAttributes,
        ) -> Handle;
        fn ConnectNamedPipe(h_named_pipe: Handle, lp_overlapped: *mut Overlapped) -> Bool;
        fn DisconnectNamedPipe(h_named_pipe: Handle) -> Bool;
        fn FlushFileBuffers(h_file: Handle) -> Bool;
        fn WaitNamedPipeW(lp_named_pipe_name: *const u16, n_time_out: Dword) -> Bool;
        fn CreateFileW(
            lp_file_name: *const u16,
            dw_desired_access: Dword,
            dw_share_mode: Dword,
            lp_security_attributes: *mut SecurityAttributes,
            dw_creation_disposition: Dword,
            dw_flags_and_attributes: Dword,
            h_template_file: Handle,
        ) -> Handle;
        fn ReadFile(
            h_file: Handle,
            lp_buffer: *mut c_void,
            n_number_of_bytes_to_read: Dword,
            lp_number_of_bytes_read: *mut Dword,
            lp_overlapped: *mut Overlapped,
        ) -> Bool;
        fn WriteFile(
            h_file: Handle,
            lp_buffer: *const c_void,
            n_number_of_bytes_to_write: Dword,
            lp_number_of_bytes_written: *mut Dword,
            lp_overlapped: *mut Overlapped,
        ) -> Bool;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(
            process_handle: Handle,
            desired_access: Dword,
            token_handle: *mut Handle,
        ) -> Bool;
        fn GetTokenInformation(
            token_handle: Handle,
            token_information_class: Dword,
            token_information: *mut c_void,
            token_information_length: Dword,
            return_length: *mut Dword,
        ) -> Bool;
        fn GetSecurityInfo(
            handle: Handle,
            object_type: Dword,
            security_info: Dword,
            ppsid_owner: *mut *mut c_void,
            ppsid_group: *mut *mut c_void,
            pp_dacl: *mut *mut c_void,
            pp_sacl: *mut *mut c_void,
            pp_security_descriptor: *mut *mut c_void,
        ) -> Dword;
        fn ConvertSidToStringSidW(sid: *mut c_void, string_sid: *mut *mut u16) -> Bool;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: Dword,
            security_descriptor: *mut *mut c_void,
            security_descriptor_size: *mut Dword,
        ) -> Bool;
    }

    struct OwnedHandle(Handle);

    // Win32 pipe and event handles are safe to transfer across threads.
    unsafe impl Send for OwnedHandle {}

    impl OwnedHandle {
        fn is_valid(&self) -> bool {
            !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE
        }

        fn as_raw(&self) -> Handle {
            self.0
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if self.is_valid() {
                unsafe {
                    CloseHandle(self.0);
                }
                self.0 = INVALID_HANDLE_VALUE;
            }
        }
    }

    struct LocalMem(*mut c_void);

    impl Drop for LocalMem {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0);
                }
                self.0 = ptr::null_mut();
            }
        }
    }

    fn to_wide_null(s: &str) -> Result<Vec<u16>, ProtocolError> {
        if s.is_empty() || s.contains('\0') {
            return Err(ProtocolError::InvalidPipeName);
        }
        let mut wide: Vec<u16> = std::ffi::OsStr::new(s).encode_wide().collect();
        wide.push(0);
        Ok(wide)
    }

    fn last_os_error() -> ProtocolError {
        ProtocolError::Io(io::Error::from_raw_os_error(unsafe {
            GetLastError() as i32
        }))
    }

    fn create_manual_event() -> Result<OwnedHandle, ProtocolError> {
        let handle = unsafe { CreateEventW(ptr::null_mut(), TRUE, FALSE, ptr::null()) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(last_os_error());
        }
        Ok(OwnedHandle(handle))
    }

    fn wait_overlapped(
        handle: Handle,
        overlapped: &mut Overlapped,
        timeout_ms: Dword,
    ) -> Result<Dword, ProtocolError> {
        let wait_res = unsafe { WaitForSingleObject(overlapped.h_event, timeout_ms) };
        if wait_res == WAIT_OBJECT_0 {
            let mut transferred: Dword = 0;
            let ok = unsafe { GetOverlappedResult(handle, overlapped, &mut transferred, FALSE) };
            if ok == FALSE {
                return Err(last_os_error());
            }
            return Ok(transferred);
        }

        // Cancel pending I/O and wait for completion so the stack OVERLAPPED and
        // caller buffer remain valid until the kernel releases them.
        // Cancellation can race a successful completion. Those bytes have
        // already left the byte stream and must advance the frame cursor.
        unsafe { CancelIoEx(handle, overlapped) };
        let mut transferred = 0;
        if unsafe { GetOverlappedResult(handle, overlapped, &mut transferred, TRUE) } != FALSE {
            return Ok(transferred);
        }
        let err = unsafe { GetLastError() };
        if wait_res == WAIT_TIMEOUT && err == ERROR_OPERATION_ABORTED && transferred == 0 {
            Err(ProtocolError::Timeout)
        } else {
            Err(ProtocolError::Io(io::Error::from_raw_os_error(err as i32)))
        }
    }

    fn read_exact_overlapped(
        handle: Handle,
        buf: &mut [u8],
        filled: &mut usize,
        deadline: Option<Instant>,
    ) -> Result<(), ProtocolError> {
        if *filled >= buf.len() {
            return Ok(());
        }
        let event = create_manual_event()?;
        while *filled < buf.len() {
            let buf = &mut buf[*filled..];
            let timeout_ms = remaining_timeout_ms(deadline)?;
            let mut overlapped = Overlapped::with_event(event.as_raw());
            let mut read_bytes: Dword = 0;
            let chunk_len = buf.len().min(u32::MAX as usize) as Dword;
            let ok = unsafe {
                ReadFile(
                    handle,
                    buf.as_mut_ptr().cast::<c_void>(),
                    chunk_len,
                    &mut read_bytes,
                    &mut overlapped,
                )
            };
            let transferred = if ok != FALSE {
                read_bytes as usize
            } else {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return Err(ProtocolError::Io(io::Error::from_raw_os_error(err as i32)));
                }
                wait_overlapped(handle, &mut overlapped, timeout_ms)? as usize
            };
            if transferred == 0 {
                return Err(ProtocolError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "named pipe closed before reading full frame",
                )));
            }
            *filled += transferred;
        }
        Ok(())
    }

    fn write_all_overlapped(
        handle: Handle,
        mut buf: &[u8],
        deadline: Option<Instant>,
    ) -> Result<(), ProtocolError> {
        let event = create_manual_event()?;
        while !buf.is_empty() {
            let timeout_ms = remaining_timeout_ms(deadline)?;
            let mut overlapped = Overlapped::with_event(event.as_raw());
            let mut written: Dword = 0;
            let chunk_len = buf.len().min(u32::MAX as usize) as Dword;
            let ok = unsafe {
                WriteFile(
                    handle,
                    buf.as_ptr().cast::<c_void>(),
                    chunk_len,
                    &mut written,
                    &mut overlapped,
                )
            };
            let transferred = if ok != FALSE {
                written as usize
            } else {
                let err = unsafe { GetLastError() };
                if err != ERROR_IO_PENDING {
                    return Err(ProtocolError::Io(io::Error::from_raw_os_error(err as i32)));
                }
                wait_overlapped(handle, &mut overlapped, timeout_ms)? as usize
            };
            if transferred == 0 {
                return Err(ProtocolError::Io(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "named pipe write returned 0 bytes",
                )));
            }
            buf = &buf[transferred..];
        }
        Ok(())
    }

    fn remaining_timeout_ms(deadline: Option<Instant>) -> Result<Dword, ProtocolError> {
        let Some(end) = deadline else {
            return Ok(INFINITE);
        };
        let now = Instant::now();
        if now >= end {
            return Err(ProtocolError::Timeout);
        }
        let rem = end.duration_since(now).as_millis();
        Ok(rem.clamp(1, (INFINITE - 1) as u128) as Dword)
    }

    /// A poll timeout never resets the per-connection frame cursor.
    #[derive(Default)]
    struct FrameReader {
        bytes: Vec<u8>,
        filled: usize,
    }

    impl FrameReader {
        fn read(
            &mut self,
            handle: Handle,
            deadline: Option<Instant>,
        ) -> Result<&[u8], ProtocolError> {
            if self.filled == 0 {
                self.bytes.resize(FRAME_HEADER_LEN, 0);
            }
            if self.bytes.len() == FRAME_HEADER_LEN {
                read_exact_overlapped(handle, &mut self.bytes, &mut self.filled, deadline)?;
                let header = self
                    .bytes
                    .as_slice()
                    .try_into()
                    .expect("fixed header length");
                let (payload_len, _, _) = decode_header(header)?;
                self.bytes.resize(FRAME_HEADER_LEN + payload_len, 0);
            }
            read_exact_overlapped(handle, &mut self.bytes, &mut self.filled, deadline)?;
            self.filled = 0;
            Ok(&self.bytes)
        }
    }

    fn sid_to_string(sid: *mut c_void) -> Option<String> {
        if sid.is_null() {
            return None;
        }
        let mut str_ptr: *mut u16 = ptr::null_mut();
        if unsafe { ConvertSidToStringSidW(sid, &mut str_ptr) } == FALSE || str_ptr.is_null() {
            return None;
        }
        let _guard = LocalMem(str_ptr.cast::<c_void>());
        let mut len = 0usize;
        unsafe {
            while *str_ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(str_ptr, len);
            Some(String::from_utf16_lossy(slice))
        }
    }

    fn get_logon_sid() -> Result<String, ProtocolError> {
        let mut raw_token: Handle = ptr::null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) } == FALSE {
            return Err(ProtocolError::SecurityDescriptor(
                "OpenProcessToken failed".to_owned(),
            ));
        }
        let token = OwnedHandle(raw_token);

        let mut needed: Dword = 0;
        let ok = unsafe {
            GetTokenInformation(
                token.as_raw(),
                TOKEN_GROUPS_INFO_CLASS,
                ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        if ok == FALSE {
            let err = unsafe { GetLastError() };
            if err != ERROR_INSUFFICIENT_BUFFER {
                return Err(ProtocolError::SecurityDescriptor(format!(
                    "GetTokenInformation size query failed: {err}"
                )));
            }
        }
        if needed < std::mem::size_of::<TokenGroups>() as Dword {
            return Err(ProtocolError::SecurityDescriptor(
                "TokenGroups buffer too small".to_owned(),
            ));
        }

        // Allocate u64-aligned storage for TOKEN_GROUPS.
        let word_count = (needed as usize).div_ceil(std::mem::size_of::<u64>());
        let mut buffer = vec![0u64; word_count];
        let ok = unsafe {
            GetTokenInformation(
                token.as_raw(),
                TOKEN_GROUPS_INFO_CLASS,
                buffer.as_mut_ptr().cast::<c_void>(),
                needed,
                &mut needed,
            )
        };
        if ok == FALSE {
            return Err(ProtocolError::SecurityDescriptor(
                "GetTokenInformation failed".to_owned(),
            ));
        }

        let groups_ptr = buffer.as_ptr().cast::<TokenGroups>();
        let count = unsafe { (*groups_ptr).group_count as usize };
        let entries_ptr = unsafe { (*groups_ptr).groups.as_ptr() };
        for idx in 0..count {
            let entry = unsafe { &*entries_ptr.add(idx) };
            if (entry.attributes & SE_GROUP_LOGON_ID) == SE_GROUP_LOGON_ID {
                if let Some(sid_str) = sid_to_string(entry.sid) {
                    return Ok(sid_str);
                }
            }
        }
        Err(ProtocolError::SecurityDescriptor(
            "logon SID not found in process token".to_owned(),
        ))
    }

    fn get_process_owner_and_group_sids() -> Result<(String, String), ProtocolError> {
        let mut owner_sid: *mut c_void = ptr::null_mut();
        let mut group_sid: *mut c_void = ptr::null_mut();
        let mut sd: *mut c_void = ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                GetCurrentProcess(),
                SE_KERNEL_OBJECT,
                OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION,
                &mut owner_sid,
                &mut group_sid,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut sd,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(ProtocolError::SecurityDescriptor(format!(
                "GetSecurityInfo failed: {status}"
            )));
        }
        let _guard = LocalMem(sd);
        let owner = sid_to_string(owner_sid).ok_or_else(|| {
            ProtocolError::SecurityDescriptor("owner SID conversion failed".into())
        })?;
        let group = sid_to_string(group_sid).ok_or_else(|| {
            ProtocolError::SecurityDescriptor("group SID conversion failed".into())
        })?;
        Ok((owner, group))
    }

    /// Build the AppContainer-compatible SDDL string mirroring `PipeSecurity.cpp`.
    pub fn build_appcontainer_sddl() -> Result<String, ProtocolError> {
        let logon_sid = get_logon_sid()?;
        let (owner_sid, group_sid) = get_process_owner_and_group_sids()?;
        Ok(format!(
            "O:{owner_sid}G:{group_sid}\
             D:(D;;GA;;;NU)(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;AC)(A;;0x1fffff;;;{logon_sid})\
             S:(ML;;NWNR;;;LW)"
        ))
    }

    struct PipeSecurityDescriptor {
        _sd_guard: LocalMem,
        attrs: SecurityAttributes,
    }

    impl PipeSecurityDescriptor {
        fn new_appcontainer() -> Result<Self, ProtocolError> {
            let sddl = build_appcontainer_sddl()?;
            let sddl_wide = to_wide_null(&sddl)?;
            let mut sd: *mut c_void = ptr::null_mut();
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl_wide.as_ptr(),
                    SDDL_REVISION_1,
                    &mut sd,
                    ptr::null_mut(),
                )
            };
            if ok == FALSE || sd.is_null() {
                return Err(ProtocolError::SecurityDescriptor(format!(
                    "ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {}",
                    unsafe { GetLastError() }
                )));
            }
            Ok(Self {
                _sd_guard: LocalMem(sd),
                attrs: SecurityAttributes {
                    n_length: std::mem::size_of::<SecurityAttributes>() as Dword,
                    lp_security_descriptor: sd,
                    b_inherit_handle: FALSE,
                },
            })
        }
    }

    /// Returns the Windows Terminal Services session ID for the current process.
    pub fn current_session_id() -> Result<u32, ProtocolError> {
        let mut session_id: Dword = 0;
        let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session_id) };
        if ok == FALSE {
            return Err(last_os_error());
        }
        Ok(session_id)
    }

    /// Windows Named Pipe server instance with AppContainer + Low Integrity SDDL.
    pub struct NamedPipeServer {
        handle: OwnedHandle,
        pipe_name: String,
        reader: FrameReader,
    }

    impl NamedPipeServer {
        /// Create a Named Pipe server bound to `pipe_name` using AppContainer SDDL.
        pub fn create(pipe_name: &str) -> Result<Self, ProtocolError> {
            let wide_name = to_wide_null(pipe_name)?;
            let mut sec = PipeSecurityDescriptor::new_appcontainer()?;
            let open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
            let pipe_mode =
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
            let raw = unsafe {
                CreateNamedPipeW(
                    wide_name.as_ptr(),
                    open_mode,
                    pipe_mode,
                    PIPE_UNLIMITED_INSTANCES,
                    65_536,
                    65_536,
                    IPC_DEFAULT_TIMEOUT_MS,
                    &mut sec.attrs,
                )
            };
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                return Err(last_os_error());
            }
            Ok(Self {
                handle: OwnedHandle(raw),
                pipe_name: pipe_name.to_owned(),
                reader: FrameReader::default(),
            })
        }

        /// Create a Named Pipe server for the current process's Windows session ID.
        pub fn create_current_session() -> Result<Self, ProtocolError> {
            let session_id = current_session_id()?;
            Self::create(&pipe_name_for_session(session_id))
        }

        /// Return the pipe path this server instance listens on.
        pub fn pipe_name(&self) -> &str {
            &self.pipe_name
        }

        /// Wait for a client to connect, returning `Err(ProtocolError::Timeout)` when `timeout` elapses.
        pub fn accept(&self, timeout: Option<Duration>) -> Result<(), ProtocolError> {
            let event = create_manual_event()?;
            let mut overlapped = Overlapped::with_event(event.as_raw());
            let ok = unsafe { ConnectNamedPipe(self.handle.as_raw(), &mut overlapped) };
            if ok != FALSE {
                return Ok(());
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_CONNECTED {
                return Ok(());
            }
            if err != ERROR_IO_PENDING {
                return Err(ProtocolError::Io(io::Error::from_raw_os_error(err as i32)));
            }
            let timeout_ms = match timeout {
                None => INFINITE,
                Some(dur) => dur.as_millis().clamp(1, (INFINITE - 1) as u128) as Dword,
            };
            wait_overlapped(self.handle.as_raw(), &mut overlapped, timeout_ms)?;
            Ok(())
        }

        /// Block until the client has read all buffered output bytes on this pipe.
        pub fn flush(&self) -> Result<(), ProtocolError> {
            let ok = unsafe { FlushFileBuffers(self.handle.as_raw()) };
            if ok == FALSE {
                return Err(last_os_error());
            }
            Ok(())
        }

        /// Disconnect the current client so this instance can accept a new connection.
        pub fn disconnect(&mut self) {
            self.reader = FrameReader::default();
            unsafe {
                DisconnectNamedPipe(self.handle.as_raw());
            }
        }

        /// Only a timeout is resumable. Disconnect on any other read error.
        pub fn read_request(
            &mut self,
            timeout: Option<Duration>,
        ) -> Result<PipeRequest, ProtocolError> {
            let deadline = timeout.map(|d| Instant::now() + d);
            decode_request(self.reader.read(self.handle.as_raw(), deadline)?)
        }

        /// Encode and write one [`PipeResponse`] to the connected client.
        pub fn write_response(
            &self,
            response: &PipeResponse,
            timeout: Option<Duration>,
        ) -> Result<(), ProtocolError> {
            let frame = encode_response(response)?;
            let deadline = timeout.map(|d| Instant::now() + d);
            write_all_overlapped(self.handle.as_raw(), &frame, deadline)
        }
    }

    /// Windows Named Pipe client with strict timeout and fail-open behavior.
    pub struct NamedPipeClient {
        handle: OwnedHandle,
        failed: std::cell::Cell<bool>,
    }

    impl NamedPipeClient {
        /// Connect to `pipe_name` within `timeout_ms` milliseconds.
        pub fn connect(pipe_name: &str, timeout_ms: u32) -> Result<Self, ProtocolError> {
            let wide_name = to_wide_null(pipe_name)?;
            let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));

            loop {
                let raw = unsafe {
                    CreateFileW(
                        wide_name.as_ptr(),
                        GENERIC_READ | GENERIC_WRITE,
                        0,
                        ptr::null_mut(),
                        OPEN_EXISTING,
                        FILE_FLAG_OVERLAPPED,
                        ptr::null_mut(),
                    )
                };
                if raw != INVALID_HANDLE_VALUE && !raw.is_null() {
                    return Ok(Self {
                        handle: OwnedHandle(raw),
                        failed: std::cell::Cell::new(false),
                    });
                }

                let err = unsafe { GetLastError() };
                if err != ERROR_PIPE_BUSY {
                    return Err(ProtocolError::Io(io::Error::from_raw_os_error(err as i32)));
                }

                let wait_ms = remaining_timeout_ms(Some(deadline))?;
                let ok = unsafe { WaitNamedPipeW(wide_name.as_ptr(), wait_ms) };
                if ok == FALSE {
                    let wait_err = unsafe { GetLastError() };
                    if wait_err == ERROR_SEM_TIMEOUT {
                        return Err(ProtocolError::Timeout);
                    }
                    return Err(ProtocolError::Io(io::Error::from_raw_os_error(
                        wait_err as i32,
                    )));
                }
            }
        }

        /// Connect to the current session's pipe with the default 20ms timeout.
        pub fn connect_current_session(timeout_ms: u32) -> Result<Self, ProtocolError> {
            let session_id = current_session_id()?;
            Self::connect(&pipe_name_for_session(session_id), timeout_ms)
        }

        /// Send one [`PipeRequest`] and wait for one [`PipeResponse`] within `timeout_ms`.
        pub fn transact(
            &self,
            request: &PipeRequest,
            timeout_ms: u32,
        ) -> Result<PipeResponse, ProtocolError> {
            let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
            let frame = encode_request(request)?;
            // No request IDs on v1: after a failed exchange a delayed response
            // must never be associated with a later request.
            if self.failed.replace(true) {
                return Err(ProtocolError::Io(io::ErrorKind::NotConnected.into()));
            }
            write_all_overlapped(self.handle.as_raw(), &frame, Some(deadline))?;
            let response = decode_response(
                FrameReader::default().read(self.handle.as_raw(), Some(deadline))?,
            )?;
            self.failed.set(false);
            Ok(response)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn partial_request_survives_idle_polls_and_back_to_back_frames() {
            let name = format!(r"\\.\pipe\Hallelujah-fragments-{}", std::process::id());
            let mut server = NamedPipeServer::create(&name).unwrap();
            let client = NamedPipeClient::connect(&name, 500).unwrap();
            let timeout = Some(Duration::from_secs(1));
            server.accept(timeout).unwrap();
            let send = |data: &[u8]| {
                write_all_overlapped(client.handle.as_raw(), data, None).unwrap();
            };
            let frame = encode_request(&PipeRequest::Ping { seq: 17 }).unwrap();
            let next = encode_request(&PipeRequest::Ping { seq: 18 }).unwrap();
            for split in 1..frame.len() {
                send(&frame[..split]);
                for _ in 0..2 {
                    assert!(matches!(
                        server.read_request(Some(Duration::from_millis(3))),
                        Err(ProtocolError::Timeout)
                    ));
                }
                send(&frame[split..]);
                send(&next);
                assert_eq!(
                    server.read_request(timeout).unwrap(),
                    PipeRequest::Ping { seq: 17 }
                );
                assert_eq!(
                    server.read_request(timeout).unwrap(),
                    PipeRequest::Ping { seq: 18 }
                );
            }
            // A disconnect in the middle of a body must not poison the next connection.
            send(&frame[..FRAME_HEADER_LEN + 1]);
            assert!(matches!(
                server.read_request(Some(Duration::from_millis(5))),
                Err(ProtocolError::Timeout)
            ));
            drop(client);
            server.disconnect();
            let second = std::thread::spawn(move || {
                let until = Instant::now() + Duration::from_secs(1);
                loop {
                    match NamedPipeClient::connect(&name, 500) {
                        Ok(client) => return client,
                        Err(ProtocolError::Io(e))
                            if e.kind() == io::ErrorKind::NotFound && Instant::now() < until =>
                        {
                            std::thread::yield_now()
                        }
                        Err(e) => panic!("reconnect failed: {e}"),
                    }
                }
            });
            server.accept(timeout).unwrap();
            let second = second.join().unwrap();
            write_all_overlapped(second.handle.as_raw(), &next, None).unwrap();
            assert_eq!(
                server.read_request(timeout).unwrap(),
                PipeRequest::Ping { seq: 18 }
            );
        }
    }
}

#[cfg(windows)]
pub use imp::{build_appcontainer_sddl, current_session_id, NamedPipeClient, NamedPipeServer};

#[cfg(not(windows))]
pub fn current_session_id() -> Result<u32, ProtocolError> {
    Err(ProtocolError::Io(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Named Pipes are only supported on Windows",
    )))
}
