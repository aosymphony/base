//! `walker-files-content-stream-of-files-dtype` — the streaming
//! content pass: consumes directory entries and yields each paired
//! with an open async reader over its bytes. This is `etr`'s
//! extract stage for large filesystems — unlike the buffered
//! `walker-files-content-of-files-dtype` it never holds a whole
//! file in memory.
//!
//! An enrichment walker — `Input` is the upstream `ItemStream`.
//! Files are *opened* lazily and serially (`then`, not
//! `buffer_unordered`) as the consumer pulls: the consumer is
//! expected to drain each reader before the next file is opened,
//! so at most one content FD is live at a time. Only regular files
//! are opened; other `d_type`s yield an empty reader.
#![forbid(unsafe_code)]

use futures::StreamExt;
use walkers_fs_core::{
    ContentReader, Dtype, FileContentStream, FileDtype, ItemStream, WalkError, Walker,
};

/// Streams content for [`FileDtype`] entries as [`FileContentStream`].
#[derive(Debug, Default, Clone, Copy)]
pub struct FilesContentStreamOfFilesDtype;

impl Walker for FilesContentStreamOfFilesDtype {
    type Input = ItemStream<FileDtype>;
    type Item = FileContentStream;

    fn walk(&self, input: ItemStream<FileDtype>) -> ItemStream<FileContentStream> {
        input.then(|res| async move { open(res?).await }).boxed()
    }
}

/// Open one entry for streaming. Regular files yield a reader over
/// the open file; every other `d_type` yields an empty reader.
async fn open(fd: FileDtype) -> Result<FileContentStream, WalkError> {
    if fd.dtype != Dtype::Regular {
        return Ok(FileContentStream { entry: fd, size: 0, reader: empty_reader() });
    }
    let file = tokio::fs::File::open(&fd.path)
        .await
        .map_err(|e| WalkError::Io(e.to_string()))?;
    let size = file
        .metadata()
        .await
        .map(|m| m.len())
        .map_err(|e| WalkError::Io(e.to_string()))?;
    Ok(FileContentStream { entry: fd, size, reader: Box::pin(file) })
}

fn empty_reader() -> ContentReader {
    Box::pin(tokio::io::empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;

    #[tokio::test]
    async fn streams_a_real_file() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a.txt");
        std::fs::write(&p, b"hello world").unwrap();

        let input: ItemStream<FileDtype> = futures::stream::iter(vec![Ok(FileDtype {
            path: p,
            dtype: Dtype::Regular,
            depth: 1,
        })])
        .boxed();

        let mut out: Vec<_> = FilesContentStreamOfFilesDtype.walk(input).collect().await;
        assert_eq!(out.len(), 1);
        let mut item = out.remove(0).unwrap();
        assert_eq!(item.size, 11);
        let mut buf = Vec::new();
        item.reader.read_to_end(&mut buf).await.unwrap();
        assert_eq!(buf, b"hello world");
    }

    #[tokio::test]
    async fn non_regular_yields_empty_reader() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path().join("sub");
        std::fs::create_dir(&d).unwrap();

        let input: ItemStream<FileDtype> = futures::stream::iter(vec![Ok(FileDtype {
            path: d,
            dtype: Dtype::Dir,
            depth: 1,
        })])
        .boxed();

        let mut out: Vec<_> = FilesContentStreamOfFilesDtype.walk(input).collect().await;
        let mut item = out.remove(0).unwrap();
        assert_eq!(item.size, 0);
        let mut buf = Vec::new();
        item.reader.read_to_end(&mut buf).await.unwrap();
        assert!(buf.is_empty());
    }
}
