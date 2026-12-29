//! Asks a web server for something small, with WinHTTP. It uses the proxy and the certificates that
//! Windows is set up with, and keeps nothing: no cookies and no cache.

use std::ffi::c_void;
use std::ptr;

use tauri::Url;
use windows::core::{w, Error, Result, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use crate::error::{AppError, AppResult};

/// The end of the name of an installer for this system.
pub const INSTALLER: &str = "_x64-setup.exe";
/// How long each step may take, in milliseconds.
const PATIENCE: i32 = 15_000;

/// The status and the body of the answer. It fails if there is none, or one of more than `limit`
/// bytes. The server learns the app's name, and nothing else about it. `url` can't have a query.
pub fn get(url: &Url, limit: usize) -> AppResult<(u16, Vec<u8>)> {
    let host = HSTRING::from(url.host_str().unwrap_or_default());
    let port = url.port_or_known_default().unwrap_or_default();
    let path = HSTRING::from(url.path());
    let flags = match url.scheme() {
        "https" => WINHTTP_FLAG_SECURE,
        _ => WINHTTP_OPEN_REQUEST_FLAGS(0),
    };

    // SAFETY: plain calls. The handles live until the end of this function and are closed in the
    // opposite order, and the texts live as long.
    let (_session, _connection, request) = unsafe {
        let session = Handle::new(WinHttpOpen(
            w!("Snapter"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        WinHttpSetTimeouts(session.0, PATIENCE, PATIENCE, PATIENCE, PATIENCE)?;
        let connection = Handle::new(WinHttpConnect(session.0, &host, port, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            &path,
            PCWSTR::null(),
            PCWSTR::null(),
            ptr::null(),
            flags,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, ptr::null_mut())?;
        (session, connection, request)
    };

    let mut status = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the buffer is a local of the size given. There is only one status, so no index.
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            ptr::null_mut(),
        )?;
    }

    let mut body = Vec::new();
    let mut part = [0u8; 8 * 1024];
    loop {
        let mut read = 0u32;
        // SAFETY: the buffer is a local of the size given.
        unsafe {
            WinHttpReadData(
                request.0,
                part.as_mut_ptr().cast(),
                part.len() as u32,
                &mut read,
            )?;
        }
        if read == 0 {
            return Ok((status as u16, body));
        }
        body.extend_from_slice(&part[..read as usize]);
        if body.len() > limit {
            return Err(AppError::Unavailable("The answer is too long.".into()));
        }
    }
}

struct Handle(*mut c_void);

impl Handle {
    /// Takes over what a function has just returned: null if it failed.
    fn new(handle: *mut c_void) -> Result<Self> {
        if handle.is_null() {
            return Err(Error::from_thread());
        }
        Ok(Self(handle))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: it is open, and nobody else has it.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}
