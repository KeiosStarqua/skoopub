//! The handful of WinHTTP calls the heartbeat needs, declared by hand so the
//! crate stays dependency-free. Parsing only handles the URLs the agent is
//! given: scheme, host, port and the rest of the request target.

use std::ffi::c_void;
use std::ptr::{null, null_mut};

const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

#[link(name = "winhttp")]
extern "system" {
    fn WinHttpOpen(
        agent: *const u16,
        access_type: u32,
        proxy: *const u16,
        proxy_bypass: *const u16,
        flags: u32,
    ) -> *mut c_void;
    fn WinHttpConnect(
        session: *mut c_void,
        server: *const u16,
        port: u16,
        reserved: u32,
    ) -> *mut c_void;
    fn WinHttpOpenRequest(
        connect: *mut c_void,
        verb: *const u16,
        object: *const u16,
        version: *const u16,
        referrer: *const u16,
        accept_types: *const *const u16,
        flags: u32,
    ) -> *mut c_void;
    fn WinHttpSendRequest(
        request: *mut c_void,
        headers: *const u16,
        headers_len: u32,
        optional: *mut c_void,
        optional_len: u32,
        total_len: u32,
        context: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(request: *mut c_void, reserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(
        request: *mut c_void,
        info_level: u32,
        name: *const u16,
        buffer: *mut c_void,
        buffer_len: *mut u32,
        index: *mut u32,
    ) -> i32;
    fn WinHttpSetTimeouts(
        handle: *mut c_void,
        resolve: i32,
        connect: i32,
        send: i32,
        receive: i32,
    ) -> i32;
    fn WinHttpCloseHandle(handle: *mut c_void) -> i32;
}

/// Closes its handle when it leaves scope, so an early error never leaks one.
struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn fail(what: &str) -> String {
    format!("{what}: {}", std::io::Error::last_os_error())
}

pub struct Url {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse_url(raw: &str) -> Result<Url, String> {
    let (secure, rest) = if let Some(rest) = raw.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = raw.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(format!(
            "unsupported url {raw:?}: expected http:// or https://"
        ));
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, raw_port)) => {
            let port: u16 = raw_port
                .parse()
                .map_err(|_| format!("url {raw:?} has an invalid port {raw_port:?}"))?;
            if port == 0 {
                return Err(format!("url {raw:?} has an invalid port 0"));
            }
            (host, port)
        }
        None => (authority, if secure { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err(format!("url {raw:?} has no host"));
    }
    Ok(Url {
        secure,
        host: host.to_string(),
        port,
        path: path.to_string(),
    })
}

/// POSTs `body` as JSON and returns the HTTP status code.
pub fn post_json(url: &str, body: &str) -> Result<u16, String> {
    let url = parse_url(url)?;
    let (agent, host, object) = (wide("net-agent/0.1"), wide(&url.host), wide(&url.path));
    let verb = wide("POST");
    let headers = wide("Content-Type: application/json\r\n");
    let flags = if url.secure { WINHTTP_FLAG_SECURE } else { 0 };

    let session = Handle(unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            null(),
            null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err(fail("WinHttpOpen"));
    }
    // Without these the loop can hang on a silent server.
    if unsafe { WinHttpSetTimeouts(session.0, 5_000, 5_000, 10_000, 10_000) } == 0 {
        return Err(fail("WinHttpSetTimeouts"));
    }

    let connect = Handle(unsafe { WinHttpConnect(session.0, host.as_ptr(), url.port, 0) });
    if connect.0.is_null() {
        return Err(fail("WinHttpConnect"));
    }

    let request = Handle(unsafe {
        WinHttpOpenRequest(
            connect.0,
            verb.as_ptr(),
            object.as_ptr(),
            null(),
            null(),
            null(),
            flags,
        )
    });
    if request.0.is_null() {
        return Err(fail("WinHttpOpenRequest"));
    }

    let sent = unsafe {
        WinHttpSendRequest(
            request.0,
            headers.as_ptr(),
            (headers.len() - 1) as u32,
            body.as_ptr() as *mut c_void,
            body.len() as u32,
            body.len() as u32,
            0,
        )
    };
    if sent == 0 {
        return Err(fail("WinHttpSendRequest"));
    }
    if unsafe { WinHttpReceiveResponse(request.0, null_mut()) } == 0 {
        return Err(fail("WinHttpReceiveResponse"));
    }

    let mut status = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            &mut status as *mut u32 as *mut c_void,
            &mut len,
            null_mut(),
        )
    };
    if ok == 0 {
        return Err(fail("WinHttpQueryHeaders"));
    }
    Ok(status as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_http_and_https_with_default_ports() {
        let url = parse_url("http://cafe.local").unwrap();
        assert!(!url.secure);
        assert_eq!(
            (url.host.as_str(), url.port, url.path.as_str()),
            ("cafe.local", 80, "/")
        );
        let url = parse_url("https://cafe.local").unwrap();
        assert!(url.secure);
        assert_eq!(
            (url.host.as_str(), url.port, url.path.as_str()),
            ("cafe.local", 443, "/")
        );
    }

    #[test]
    fn keeps_explicit_port_path_and_query() {
        let url = parse_url("http://cafe.local:8080/api/heartbeat?site=1").unwrap();
        assert_eq!(url.port, 8080);
        assert_eq!(url.path, "/api/heartbeat?site=1");
    }

    #[test]
    fn rejects_other_schemes_and_bad_hosts() {
        assert!(parse_url("ftp://cafe.local").is_err());
        assert!(parse_url("cafe.local/report").is_err());
        assert!(parse_url("http://").is_err());
        assert!(parse_url("http://:8080/x").is_err());
    }

    #[test]
    fn rejects_bad_ports() {
        assert!(parse_url("http://cafe.local:0/x").is_err());
        assert!(parse_url("http://cafe.local:http/x").is_err());
    }
}
