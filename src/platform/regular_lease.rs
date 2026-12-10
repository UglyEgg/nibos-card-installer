//! Owned, read-only regular-file proof. This is not a physical-device lease or authorization.
use anyhow::{Context, Result, ensure};
use std::{
    fmt,
    fs::{File, TryLockError},
    io::{Read, Seek, SeekFrom},
    path::Path,
};

#[derive(Debug)]
pub struct Busy;
impl fmt::Display for Busy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("regular file is already locked")
    }
}
impl std::error::Error for Busy {}

#[derive(Debug)]
pub struct Changed;
impl fmt::Display for Changed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("reviewed regular file identity or capacity changed")
    }
}
impl std::error::Error for Changed {}

#[derive(Debug, PartialEq, Eq)]
enum Identity {
    #[cfg(unix)]
    Unix { device: u64, inode: u64 },
    #[cfg(windows)]
    Windows { volume: u64, file: [u8; 16] },
}

fn identity(file: &File) -> Result<(Identity, u64)> {
    let metadata = file.metadata().context("inspect held regular file")?;
    ensure!(metadata.is_file(), "lease input is not a regular file");
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        Identity::Unix {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    };
    #[cfg(windows)]
    let id = {
        use std::{mem, os::windows::io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx,
        };
        let mut info = FILE_ID_INFO::default();
        // SAFETY: live held file and initialized buffer of the requested native ABI type.
        ensure!(
            unsafe {
                GetFileInformationByHandleEx(
                    file.as_raw_handle(),
                    FileIdInfo,
                    (&mut info as *mut FILE_ID_INFO).cast(),
                    mem::size_of::<FILE_ID_INFO>() as u32,
                )
            } != 0,
            "cannot inspect held file identity: {}",
            std::io::Error::last_os_error()
        );
        Identity::Windows {
            volume: info.VolumeSerialNumber,
            file: info.FileId.Identifier,
        }
    };
    Ok((id, metadata.len()))
}

/// Review retains the original open object; locking consumes it without reopening a path.
/// No Clone, serialization, raw-handle export or writable-target conversion is provided.
pub struct Review {
    file: File,
    identity: Identity,
    size: u64,
}
impl fmt::Debug for Review {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Review")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}
impl Review {
    pub fn open(path: &Path) -> Result<Self> {
        let file = crate::platform::open_regular(path)?;
        let (identity, size) = identity(&file)?;
        Ok(Self {
            file,
            identity,
            size,
        })
    }
    pub fn capacity(&self) -> u64 {
        self.size
    }
    pub fn try_lock(self) -> Result<Lease> {
        match self.file.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => return Err(Busy.into()),
            Err(TryLockError::Error(error)) => {
                return Err(error).context("lock reviewed regular file");
            }
        }
        let mut lease = Lease {
            review: self,
            valid: true,
        };
        lease.verify()?;
        Ok(lease)
    }
}

/// Locks and the sole descriptor live together and are released when the owner drops/exits.
/// Unix file locks are advisory. No claim about volume locking or content integrity is made.
pub struct Lease {
    review: Review,
    valid: bool,
}
impl fmt::Debug for Lease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lease")
            .field("valid", &self.valid)
            .finish_non_exhaustive()
    }
}
impl Lease {
    /// A successful release acknowledgement requires an explicit successful unlock.
    /// Drop remains the fallback on abandonment or errors, without acknowledging success.
    pub fn release(self) -> Result<()> {
        self.review
            .file
            .unlock()
            .context("release held regular-file claim")
    }
    pub fn verify(&mut self) -> Result<()> {
        if !self.valid {
            return Err(Changed.into());
        }
        let observed = match identity(&self.review.file) {
            Ok(observed) => observed,
            Err(error) => {
                self.valid = false;
                return Err(error);
            }
        };
        if observed.0 != self.review.identity || observed.1 != self.review.size {
            self.valid = false;
            return Err(Changed.into());
        }
        Ok(())
    }
    pub fn read_exact_at(&mut self, offset: u64, bytes: &mut [u8]) -> Result<()> {
        self.verify()?;
        ensure!(
            offset
                .checked_add(bytes.len() as u64)
                .is_some_and(|end| end <= self.review.size),
            "lease read exceeds reviewed capacity"
        );
        let result: std::io::Result<()> = (|| {
            self.review.file.seek(SeekFrom::Start(offset))?;
            self.review.file.read_exact(bytes)?;
            Ok(())
        })();
        if result.is_err() {
            self.valid = false;
        }
        result.context("read held regular file")?;
        self.verify()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn review_retains_identity_checks_capacity_and_releases_failed_locks() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture");
        fs::write(&path, b"original").unwrap();
        let review = Review::open(&path).unwrap();
        fs::write(&path, b"different-size").unwrap();
        assert!(review.try_lock().unwrap_err().is::<Changed>());
        let mut lease = Review::open(&path).unwrap().try_lock().unwrap();
        let error = Review::open(&path).unwrap().try_lock().unwrap_err();
        assert!(error.is::<Busy>(), "{error:#}");
        assert!(lease.read_exact_at(u64::MAX, &mut [0; 1]).is_err());
        lease.verify().unwrap(); // Invalid client offsets do not mutate the resource.
        drop(lease);
        Review::open(&path).unwrap().try_lock().unwrap();
        assert!(Review::open(dir.path()).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn renamed_paths_cannot_retarget_the_reviewed_object_and_invalidity_is_sticky() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture");
        let old = dir.path().join("original");
        fs::write(&path, b"original").unwrap();
        let review = Review::open(&path).unwrap();
        fs::rename(&path, &old).unwrap();
        fs::write(&path, b"replaced").unwrap();
        let mut lease = review.try_lock().unwrap();
        let mut bytes = [0; 8];
        lease.read_exact_at(0, &mut bytes).unwrap();
        assert_eq!(&bytes, b"original");
        assert_eq!(fs::read(&path).unwrap(), b"replaced");
        // Unix locks are advisory: an uncooperative writer can resize the held object.
        fs::OpenOptions::new()
            .write(true)
            .open(&old)
            .unwrap()
            .set_len(7)
            .unwrap();
        assert!(lease.verify().unwrap_err().is::<Changed>());
        fs::OpenOptions::new()
            .write(true)
            .open(&old)
            .unwrap()
            .set_len(8)
            .unwrap();
        assert!(lease.verify().unwrap_err().is::<Changed>());
        assert!(lease.read_exact_at(0, &mut bytes).is_err());
    }
}
