//! THE TIME LIMITS OF AN OBJECT STORE'S REQUESTS: a limit on SILENCE, never
//! on the length of a transfer. A blocking client without limits of its own
//! ends every request and every whole read after 30 s, whatever still moves:
//! a large object over a slow line could be neither written nor read.
//!
//! - connecting: [`CONNECT`];
//! - a request: [`limit`], the silence plus the time its body takes at
//!   [`SLOWEST`] bytes a second; a peer that is gone ends it earlier
//!   (unacknowledged data, keep-alive);
//! - a body: [`read_body`], each read within [`SILENCE`].

use std::io::Read;
use std::time::Duration;

use reqwest::blocking::{Client, Response};

use crate::backend::StorageError;

pub(crate) const CONNECT: Duration = Duration::from_secs(15);
pub(crate) const SILENCE: Duration = Duration::from_secs(300);
/// The slowest line a body may take, in bytes a second.
pub(crate) const SLOWEST: u64 = 64 * 1024;

pub(crate) fn client() -> Result<Client, StorageError> {
    let b = Client::builder().connect_timeout(CONNECT).timeout(SILENCE).tcp_keepalive(Duration::from_secs(30));
    #[cfg(target_os = "linux")]
    let b = b.tcp_user_timeout(Duration::from_secs(120));
    b.build().map_err(|e| StorageError::Backend(format!("http client build: {e}")))
}

/// How long a request with a body of `len` bytes may take until its answer.
pub(crate) fn limit(len: usize) -> Duration {
    SILENCE + Duration::from_secs(len as u64 / SLOWEST)
}

/// The whole body, for as long as it keeps coming.
pub(crate) fn read_body(mut resp: Response) -> std::io::Result<Vec<u8>> {
    // (a length the peer says is no reason to take that memory at once)
    let mut b = Vec::with_capacity(resp.content_length().unwrap_or(0).min(64 << 20) as usize);
    resp.read_to_end(&mut b)?;
    Ok(b)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::Write;

    /// A store that answers one request after `before`, its body in pieces
    /// with `between` of quiet: a slow line, in small.
    pub(crate) fn slow_store(before: Duration, between: Duration, pieces: usize) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut head = Vec::new();
            let mut b = [0u8; 4096];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                match c.read(&mut b) {
                    Ok(n) if n > 0 => head.extend_from_slice(&b[..n]),
                    _ => return,
                }
            }
            std::thread::sleep(before);
            let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", pieces * 4);
            for _ in 0..pieces {
                std::thread::sleep(between);
                let _ = c.write_all(b"data");
            }
            // the peer reads to its end before the socket goes
            let _ = c.shutdown(std::net::Shutdown::Write);
            while c.read(&mut b).is_ok_and(|n| n > 0) {}
        });
        addr
    }

    #[test]
    fn the_limit_grows_with_the_body() {
        assert_eq!(limit(0), SILENCE);
        assert!(limit(5 << 30) >= Duration::from_secs(80_000), "five gibibytes at the slowest line");
    }

    /// A body that keeps coming is read to its end, though the whole takes
    /// longer than the limit of one read.
    #[test]
    fn a_slow_body_is_read_to_its_end() {
        let url = slow_store(Duration::ZERO, Duration::from_millis(150), 10);
        let c = Client::builder().timeout(Duration::from_millis(600)).build().unwrap();
        let b = read_body(c.get(url).send().unwrap()).unwrap();
        assert_eq!(b.len(), 40);
    }
}
