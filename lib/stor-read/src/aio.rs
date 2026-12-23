//! ASYNC ACCESS — any [`Storage`] from async code, streams included.
//!
//! The backends are synchronous (blocking I/O, one signed request per call);
//! [`AsyncStorage`] runs every call on tokio's blocking pool, so an async
//! service never blocks its reactor on storage. Objects stream both ways
//! through bounded channels — the channel's depth is the backpressure, so a
//! slow consumer holds the producer instead of a growing buffer:
//!
//! - [`AsyncStorage::get_object_chunks`]: the object as chunks of a chosen
//!   size, read from [`Storage::get_object_reader`];
//! - [`AsyncStorage::put_object_chunks`]: chunks from a channel, written
//!   through [`Storage::put_object_stream`] (S3: in parts, POSIX: into the
//!   temp file), never held whole.

use std::io::Read;
use std::sync::Arc;

use tokio::sync::mpsc;

use crate::backend::{Storage, StorageError, StorageStats};

/// How many chunks a stream holds in flight.
pub const STREAM_DEPTH: usize = 4;

/// An async front of a storage backend.
#[derive(Clone)]
pub struct AsyncStorage {
    inner: Arc<dyn Storage>,
}

impl AsyncStorage {
    pub fn new(inner: Arc<dyn Storage>) -> Self {
        Self { inner }
    }

    /// The backend behind it.
    pub fn inner(&self) -> &Arc<dyn Storage> {
        &self.inner
    }

    async fn blocking<T: Send + 'static>(&self, f: impl FnOnce(&dyn Storage) -> Result<T, StorageError> + Send + 'static) -> Result<T, StorageError> {
        let s = self.inner.clone();
        tokio::task::spawn_blocking(move || f(&*s)).await.map_err(|e| StorageError::Backend(format!("storage task: {e}")))?
    }

    pub async fn put_object(&self, key: &str, data: Vec<u8>) -> Result<StorageStats, StorageError> {
        let key = key.to_string();
        self.blocking(move |s| s.put_object(&key, &data)).await
    }

    pub async fn get_object(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        let key = key.to_string();
        self.blocking(move |s| s.get_object(&key)).await
    }

    pub async fn get_object_range(&self, key: &str, offset: u64, len: u64) -> Result<Option<Vec<u8>>, StorageError> {
        let key = key.to_string();
        self.blocking(move |s| s.get_object_range(&key, offset, len)).await
    }

    pub async fn head_object(&self, key: &str) -> Result<bool, StorageError> {
        let key = key.to_string();
        self.blocking(move |s| s.head_object(&key)).await
    }

    pub async fn delete_object(&self, key: &str) -> Result<(), StorageError> {
        let key = key.to_string();
        self.blocking(move |s| s.delete_object(&key)).await
    }

    pub async fn list_prefix(&self, prefix: &str) -> Result<Vec<String>, StorageError> {
        let prefix = prefix.to_string();
        self.blocking(move |s| s.list_prefix(&prefix)).await
    }

    /// The object as chunks of `chunk` bytes (the last one shorter); `None`
    /// if it doesn't exist. A read error ends the stream with that error.
    pub async fn get_object_chunks(&self, key: &str, chunk: usize) -> Result<Option<mpsc::Receiver<Result<Vec<u8>, StorageError>>>, StorageError> {
        let key = key.to_string();
        let Some(mut reader) = self.blocking(move |s| s.get_object_reader(&key)).await? else {
            return Ok(None);
        };
        let chunk = chunk.max(1);
        let (tx, rx) = mpsc::channel(STREAM_DEPTH);
        tokio::task::spawn_blocking(move || loop {
            let mut buf = Vec::with_capacity(chunk);
            match (&mut reader).take(chunk as u64).read_to_end(&mut buf) {
                Ok(0) => return,
                Ok(_) => {
                    if tx.blocking_send(Ok(buf)).is_err() {
                        return; // the consumer went away
                    }
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(StorageError::Io(e)));
                    return;
                }
            }
        });
        Ok(Some(rx))
    }

    /// Write the chunks the channel brings (to its close) as `key`, streamed.
    /// `size` is the total when known (it sizes S3's parts).
    pub async fn put_object_chunks(&self, key: &str, rx: mpsc::Receiver<Vec<u8>>, size: Option<u64>) -> Result<StorageStats, StorageError> {
        let key = key.to_string();
        self.blocking(move |s| s.put_object_stream(&key, &mut ChannelReader { rx, buf: Vec::new(), pos: 0 }, size)).await
    }
}

/// A blocking reader over a channel of chunks (runs on the blocking pool).
struct ChannelReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.buf.len() {
            match self.rx.blocking_recv() {
                Some(b) => {
                    self.buf = b;
                    self.pos = 0;
                }
                None => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::MemStorage;

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread().build().unwrap()
    }

    #[test]
    fn plain_calls_run_off_the_reactor() {
        rt().block_on(async {
            let a = AsyncStorage::new(Arc::new(MemStorage::new()));
            a.put_object("k", b"value".to_vec()).await.unwrap();
            assert_eq!(a.get_object("k").await.unwrap().as_deref(), Some(&b"value"[..]));
            assert_eq!(a.get_object_range("k", 1, 3).await.unwrap().as_deref(), Some(&b"alu"[..]));
            assert!(a.head_object("k").await.unwrap());
            assert_eq!(a.list_prefix("").await.unwrap(), ["k"]);
            a.delete_object("k").await.unwrap();
            assert!(!a.head_object("k").await.unwrap());
        });
    }

    #[test]
    fn chunks_stream_in_and_out() {
        rt().block_on(async {
            let a = AsyncStorage::new(Arc::new(MemStorage::new()));
            let (tx, rx) = mpsc::channel(STREAM_DEPTH);
            let producer = tokio::spawn(async move {
                for i in 0..10u8 {
                    tx.send(vec![i; 1000]).await.unwrap();
                }
            });
            let st = a.put_object_chunks("s", rx, None).await.unwrap();
            producer.await.unwrap();
            assert_eq!(st.bytes_written, 10_000);
            let mut rx = a.get_object_chunks("s", 4096).await.unwrap().unwrap();
            let mut sizes = Vec::new();
            let mut all = Vec::new();
            while let Some(c) = rx.recv().await {
                let c = c.unwrap();
                sizes.push(c.len());
                all.extend(c);
            }
            assert_eq!(sizes, [4096, 4096, 1808]);
            assert_eq!(all[0], 0);
            assert_eq!(all[9_999], 9);
            assert!(a.get_object_chunks("missing", 10).await.unwrap().is_none());
        });
    }
}
