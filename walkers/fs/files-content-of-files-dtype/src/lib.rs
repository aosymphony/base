//! `walker-files-content-of-files-dtype` — reads file content:
//! consumes directory entries and yields them enriched with their
//! bytes. This is `etr`'s extract stage for the fs path.
//!
//! An enrichment walker — `Input` is the upstream `ItemStream`.
//! Content reads fan out across entries via `buffer_unordered`.
//! Only regular files are read; other `d_type`s pass through with
//! empty content.
#![forbid(unsafe_code)]

use futures::StreamExt;
use walkers_fs_core::{Dtype, FileContent, FileDtype, ItemStream, WalkError, Walker};

/// How many content reads run concurrently.
const CONCURRENCY: usize = 32;

/// Enriches [`FileDtype`] entries with [`FileContent`].
#[derive(Debug, Default, Clone, Copy)]
pub struct FilesContentOfFilesDtype;

impl Walker for FilesContentOfFilesDtype {
    type Input = ItemStream<FileDtype>;
    type Item = FileContent;

    fn walk(&self, input: ItemStream<FileDtype>) -> ItemStream<FileContent> {
        input
            .map(|res| async move {
                let fd = res?;
                let content = if fd.dtype == Dtype::Regular {
                    tokio::fs::read(&fd.path)
                        .await
                        .map_err(|e| WalkError::Io(e.to_string()))?
                } else {
                    Vec::new()
                };
                Ok(FileContent { entry: fd, content })
            })
            .buffer_unordered(CONCURRENCY)
            .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_a_real_file() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("a.txt");
        std::fs::write(&p, b"hello").unwrap();

        let input: ItemStream<FileDtype> = futures::stream::iter(vec![Ok(FileDtype {
            path: p,
            dtype: Dtype::Regular,
            depth: 1,
        })])
        .boxed();

        let out: Vec<_> = FilesContentOfFilesDtype.walk(input).collect().await;
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].as_ref().unwrap().content, b"hello");
    }
}
