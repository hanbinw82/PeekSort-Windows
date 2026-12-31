use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use thiserror::Error;

/// Errors returned by positioned [`ByteSource`] reads.
#[derive(Debug, Error)]
pub enum ByteSourceError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("read budget exceeded (requested {requested} total bytes, limit {limit})")]
    BudgetExceeded { requested: u64, limit: u64 },

    #[error("preview read cancelled")]
    Cancelled,

    #[error("invalid read range at offset {offset} (source len {len})")]
    InvalidRange { offset: u64, len: u64 },
}

/// Cross-platform, lock-free positioned read abstraction.
///
/// Implementations MUST NOT rely on mutable shared seek cursors so that multiple
/// preview stages can concurrently inspect headers, footers, and virtual windows
/// of multi-gigabyte files without races or full-file buffering.
pub trait ByteSource: Send + Sync {
    /// Total byte length of the underlying source.
    fn len(&self) -> u64;

    /// Returns `true` when the source has zero bytes.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reads up to `buf.len()` bytes starting at `offset`.
    /// Returns `Ok(0)` at or beyond EOF.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ByteSourceError>;

    /// Optional display name or filename (used for diagnostics and extension hints).
    fn source_name(&self) -> Option<&str> {
        None
    }

    /// Reads exactly `buf.len()` bytes starting at `offset`, looping on short reads.
    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), ByteSourceError> {
        let mut filled = 0usize;
        while filled < buf.len() {
            let n = self.read_at(offset + filled as u64, &mut buf[filled..])?;
            if n == 0 {
                return Err(ByteSourceError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!(
                        "unexpected EOF at offset {} (needed {} more bytes)",
                        offset + filled as u64,
                        buf.len() - filled
                    ),
                )));
            }
            filled += n;
        }
        Ok(())
    }

    /// Reads up to `max_len` bytes starting at `offset`, clamped to EOF.
    fn read_vec_at(&self, offset: u64, max_len: usize) -> Result<Vec<u8>, ByteSourceError> {
        let total_len = self.len();
        if offset >= total_len || max_len == 0 {
            return Ok(Vec::new());
        }
        let available = (total_len - offset).min(max_len as u64) as usize;
        let mut buf = vec![0u8; available];
        let mut filled = 0usize;
        while filled < available {
            let n = self.read_at(offset + filled as u64, &mut buf[filled..])?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        buf.truncate(filled);
        Ok(buf)
    }

    /// Reads up to `max_len` bytes from the beginning of the source.
    fn read_head(&self, max_len: usize) -> Result<Vec<u8>, ByteSourceError> {
        self.read_vec_at(0, max_len)
    }

    /// Reads up to `max_len` bytes from the end of the source, returning `(start_offset, bytes)`.
    fn read_tail(&self, max_len: usize) -> Result<(u64, Vec<u8>), ByteSourceError> {
        let total_len = self.len();
        let take = (max_len as u64).min(total_len);
        let start = total_len - take;
        let data = self.read_vec_at(start, take as usize)?;
        Ok((start, data))
    }
}

impl<T: ByteSource + ?Sized> ByteSource for &T {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ByteSourceError> {
        (**self).read_at(offset, buf)
    }

    fn source_name(&self) -> Option<&str> {
        (**self).source_name()
    }
}

impl<T: ByteSource + ?Sized> ByteSource for Arc<T> {
    fn len(&self) -> u64 {
        (**self).len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ByteSourceError> {
        (**self).read_at(offset, buf)
    }

    fn source_name(&self) -> Option<&str> {
        (**self).source_name()
    }
}

/// File-backed [`ByteSource`] using OS positioned I/O (`pread` on Unix, `seek_read` on Windows).
#[derive(Debug)]
pub struct FileByteSource {
    file: File,
    len: u64,
    name: Option<String>,
}

impl FileByteSource {
    /// Opens a file read-only and caches its metadata length.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, ByteSourceError> {
        let path_ref = path.as_ref();
        let file = File::open(path_ref)?;
        let len = file.metadata()?.len();
        let name = path_ref
            .file_name()
            .and_then(|s| s.to_str())
            .map(ToOwned::to_owned);
        Ok(Self { file, len, name })
    }

    /// Wraps an already-opened [`File`].
    pub fn from_file(file: File, name: Option<String>) -> Result<Self, ByteSourceError> {
        let len = file.metadata()?.len();
        Ok(Self { file, len, name })
    }
}

impl ByteSource for FileByteSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ByteSourceError> {
        if offset >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let max_readable = (self.len - offset).min(buf.len() as u64) as usize;
        let target = &mut buf[..max_readable];

        #[cfg(unix)]
        {
            use std::os::unix::fs::FileExt;
            let n = self.file.read_at(target, offset)?;
            Ok(n)
        }

        #[cfg(windows)]
        {
            use std::os::windows::fs::FileExt;
            let n = self.file.seek_read(target, offset)?;
            Ok(n)
        }
    }

    fn source_name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

/// In-memory [`ByteSource`] backed by a shared byte buffer.
#[derive(Debug, Clone)]
pub struct MemoryByteSource {
    data: Arc<[u8]>,
    name: Option<String>,
}

impl MemoryByteSource {
    pub fn new(data: impl Into<Arc<[u8]>>, name: Option<String>) -> Self {
        Self {
            data: data.into(),
            name,
        }
    }

    pub fn from_vec(data: Vec<u8>) -> Self {
        Self {
            data: Arc::from(data),
            name: None,
        }
    }

    pub fn from_slice(data: &[u8]) -> Self {
        Self {
            data: Arc::from(data),
            name: None,
        }
    }
}

impl ByteSource for MemoryByteSource {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ByteSourceError> {
        let total = self.data.len() as u64;
        if offset >= total || buf.is_empty() {
            return Ok(0);
        }
        let start = offset as usize;
        let available = self.data.len() - start;
        let to_copy = available.min(buf.len());
        buf[..to_copy].copy_from_slice(&self.data[start..start + to_copy]);
        Ok(to_copy)
    }

    fn source_name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

/// Sub-range window over an underlying [`ByteSource`].
#[derive(Debug)]
pub struct SliceByteSource<S> {
    inner: S,
    base_offset: u64,
    len: u64,
    name: Option<String>,
}

impl<S: ByteSource> SliceByteSource<S> {
    pub fn new(
        inner: S,
        base_offset: u64,
        len: u64,
        name: Option<String>,
    ) -> Result<Self, ByteSourceError> {
        let inner_len = inner.len();
        let end = base_offset
            .checked_add(len)
            .ok_or(ByteSourceError::InvalidRange {
                offset: base_offset,
                len: inner_len,
            })?;
        if end > inner_len {
            return Err(ByteSourceError::InvalidRange {
                offset: base_offset,
                len: inner_len,
            });
        }
        Ok(Self {
            inner,
            base_offset,
            len,
            name,
        })
    }
}

impl<S: ByteSource> ByteSource for SliceByteSource<S> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ByteSourceError> {
        if offset >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let max_readable = (self.len - offset).min(buf.len() as u64) as usize;
        self.inner
            .read_at(self.base_offset + offset, &mut buf[..max_readable])
    }

    fn source_name(&self) -> Option<&str> {
        self.name.as_deref().or_else(|| self.inner.source_name())
    }
}

/// Decorator enforcing strict O(1) total byte-read caps and cooperative cancellation.
#[derive(Debug)]
pub struct BudgetedByteSource<S> {
    inner: S,
    max_total_bytes: u64,
    bytes_read: AtomicU64,
    cancel: Arc<AtomicBool>,
}

impl<S: ByteSource> BudgetedByteSource<S> {
    /// Creates a budgeted wrapper with a hard total byte read limit.
    pub fn new(inner: S, max_total_bytes: u64) -> Self {
        Self {
            inner,
            max_total_bytes,
            bytes_read: AtomicU64::new(0),
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Creates a budgeted wrapper sharing an external cooperative cancellation flag.
    pub fn with_cancel(inner: S, max_total_bytes: u64, cancel: Arc<AtomicBool>) -> Self {
        Self {
            inner,
            max_total_bytes,
            bytes_read: AtomicU64::new(0),
            cancel,
        }
    }

    /// Total bytes actually read through this wrapper so far.
    pub fn bytes_read(&self) -> u64 {
        self.bytes_read.load(Ordering::Relaxed)
    }

    /// Hard byte budget limit configured on this wrapper.
    pub fn max_total_bytes(&self) -> u64 {
        self.max_total_bytes
    }

    /// Remaining read budget in bytes.
    pub fn remaining_budget(&self) -> u64 {
        self.max_total_bytes.saturating_sub(self.bytes_read())
    }

    /// Shared cancellation handle; setting it to `true` aborts subsequent reads immediately.
    pub fn cancel_token(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }

    /// Returns `true` if cancellation has been requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Borrows the underlying [`ByteSource`].
    pub fn inner(&self) -> &S {
        &self.inner
    }
}

impl<S: ByteSource> ByteSource for BudgetedByteSource<S> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize, ByteSourceError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ByteSourceError::Cancelled);
        }
        let total_len = self.inner.len();
        if offset >= total_len || buf.is_empty() {
            return Ok(0);
        }

        // Clamp to actual remaining bytes in source so stack buffers larger than a tiny
        // file do not falsely trip the read budget.
        let planned = (total_len - offset).min(buf.len() as u64);

        // Atomically check budget before performing I/O.
        let current = self.bytes_read.load(Ordering::Relaxed);
        let projected = current.saturating_add(planned);
        if projected > self.max_total_bytes {
            return Err(ByteSourceError::BudgetExceeded {
                requested: projected,
                limit: self.max_total_bytes,
            });
        }

        let n = self.inner.read_at(offset, &mut buf[..planned as usize])?;
        let new_total = self
            .bytes_read
            .fetch_add(n as u64, Ordering::Relaxed)
            .saturating_add(n as u64);
        if new_total > self.max_total_bytes {
            return Err(ByteSourceError::BudgetExceeded {
                requested: new_total,
                limit: self.max_total_bytes,
            });
        }
        Ok(n)
    }

    fn source_name(&self) -> Option<&str> {
        self.inner.source_name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_and_cancellation_are_enforced() {
        let src = MemoryByteSource::from_vec(vec![42u8; 4096]);
        let cancel = Arc::new(AtomicBool::new(false));
        let budgeted = BudgetedByteSource::with_cancel(src, 1024, Arc::clone(&cancel));

        let mut buf = [0u8; 512];
        assert_eq!(budgeted.read_at(0, &mut buf).unwrap(), 512);
        assert_eq!(budgeted.bytes_read(), 512);
        assert_eq!(budgeted.read_at(512, &mut buf).unwrap(), 512);
        assert_eq!(budgeted.remaining_budget(), 0);

        let err = budgeted.read_at(1024, &mut buf).unwrap_err();
        assert!(matches!(err, ByteSourceError::BudgetExceeded { .. }));

        cancel.store(true, Ordering::Relaxed);
        let err = budgeted.read_at(0, &mut buf).unwrap_err();
        assert!(matches!(err, ByteSourceError::Cancelled));
    }

    #[test]
    fn slice_source_bounds_reads() {
        let src = MemoryByteSource::from_slice(b"0123456789abcdef");
        let slice = SliceByteSource::new(src, 4, 6, Some("inner.bin".into())).unwrap();
        assert_eq!(slice.len(), 6);
        assert_eq!(slice.read_head(64).unwrap(), b"456789");
        assert_eq!(slice.source_name(), Some("inner.bin"));
    }
}
