use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, RecvTimeoutError, Sender},
    thread,
    time::Duration,
};
use windows_sys::Win32::Networking::WinHttp::*;

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn parse_pp(bytes: &[u8]) -> Option<f32> {
    let data: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if data.pointer("/state/number")?.as_u64()? != 2 {
        return None;
    }
    let pp = data.pointer("/play/pp/current")?.as_f64()? as f32;
    (pp.is_finite() && pp >= 0.).then_some(pp)
}

/// Reads only the local tosu API, without a proxy or HTTP redirects.
fn fetch_pp(connection: &Handle) -> Option<f32> {
    unsafe {
        let request = Handle::new(WinHttpOpenRequest(
            connection.0,
            wide("GET").as_ptr(),
            wide("/json/v2").as_ptr(),
            null(),
            null(),
            null(),
            0,
        ))?;
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        if WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_REDIRECT_POLICY,
            (&policy as *const u32).cast(),
            4,
        ) == 0
            || WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
        {
            return None;
        }
        let mut status = 0u32;
        let mut size = 4;
        if WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut status as *mut u32).cast(),
            &mut size,
            null_mut(),
        ) == 0
            || status != 200
        {
            return None;
        }
        let mut body = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            let mut read = 0;
            if WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            ) == 0
            {
                return None;
            }
            if read == 0 {
                break;
            }
            if body.len() + read as usize > 2 * 1024 * 1024 {
                return None;
            }
            body.extend_from_slice(&buffer[..read as usize]);
        }
        parse_pp(&body)
    }
}

fn connect(port: u16) -> Option<(Handle, Handle)> {
    unsafe {
        let session = Handle::new(WinHttpOpen(
            wide("OsuGlass").as_ptr(),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, 300, 300, 300, 350) == 0 {
            return None;
        }
        let connection = Handle::new(WinHttpConnect(
            session.0,
            wide("127.0.0.1").as_ptr(),
            port,
            0,
        ))?;
        Some((connection, session))
    }
}

pub struct PpMeter {
    _stop: Sender<()>,
    values: Receiver<Option<f32>>,
    latest: Option<f32>,
}

impl PpMeter {
    pub fn new() -> Self {
        let (stop, cancelled) = mpsc::channel();
        let (send, values) = mpsc::sync_channel(1);
        thread::spawn(move || {
            let mut connection = connect(24050);
            loop {
                if connection.is_none() {
                    connection = connect(24050);
                }
                let pp = connection
                    .as_ref()
                    .and_then(|(connection, _)| fetch_pp(connection));
                let _ = send.try_send(pp);
                let interval = if pp.is_some() { 250 } else { 1000 };
                if !matches!(
                    cancelled.recv_timeout(Duration::from_millis(interval)),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        Self {
            _stop: stop,
            values,
            latest: None,
        }
    }

    pub fn value(&mut self) -> Option<f32> {
        while let Ok(value) = self.values.try_recv() {
            self.latest = value;
        }
        self.latest
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_local_http_sample() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0);
                request.extend_from_slice(&buffer[..read]);
            }
            assert!(request.starts_with(b"GET /json/v2 HTTP/"));
            let body = br#"{"state":{"number":2},"play":{"pp":{"current":207.4}}}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            stream.write_all(body).unwrap();
        });
        let (connection, _session) = connect(port).unwrap();
        assert_eq!(fetch_pp(&connection), Some(207.4));
        server.join().unwrap();
    }
    #[test]
    fn reads_current_play_pp_only() {
        assert_eq!(
            parse_pp(br#"{"state":{"number":2},"play":{"pp":{"current":207.4,"fc":500}}}"#),
            Some(207.4)
        );
        assert_eq!(
            parse_pp(br#"{"state":{"number":0},"play":{"pp":{"current":207}}}"#),
            None
        );
        assert_eq!(
            parse_pp(br#"{"state":{"number":2},"play":{"pp":{"current":0}}}"#),
            Some(0.)
        );
        assert_eq!(
            parse_pp(br#"{"state":{"number":2},"play":{"pp":{"current":-1}}}"#),
            None
        );
        assert_eq!(parse_pp(br#"{"play":{"pp":{"fc":500}}}"#), None);
    }
}
