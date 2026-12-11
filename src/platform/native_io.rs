//! I/O for an already opened native descriptor. This does not authorize or claim media.
//! The privileged producer must establish topology, exclusivity and insertion binding.
use super::sector_io::{Geometry, SectorDevice, SectorIo};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

#[cfg(target_os = "macos")]
type Binding = (u64, u64, u64);
#[cfg(windows)]
type Binding = [u32; 3];

/// No path opener, Clone, serialization or handle export. Construction consumes a
/// descriptor capability obtained by the caller. It cannot elevate its permissions.
/// This is a byte-I/O object, not a physical-media lease or proof of eligibility.
pub struct NativeFile {
    file: File,
    #[cfg(any(target_os = "macos", windows))]
    binding: Binding,
}
impl NativeFile {
    pub fn from_opened(file: File, expected_capacity: u64) -> io::Result<SectorIo<Self>> {
        SectorIo::new(Self::from_owned(file, expected_capacity)?)
    }
    pub(crate) fn from_owned(file: File, expected_capacity: u64) -> io::Result<Self> {
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            drop(file);
            let _ = expected_capacity;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "native descriptor I/O requires macOS or Windows",
            ))
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            let (geometry, binding) = query(&file)?;
            if geometry.capacity != expected_capacity {
                return Err(io::Error::other(
                    "opened native capacity differs from prepared capacity",
                ));
            }
            Ok(Self { file, binding })
        }
    }

    fn range(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let g = self.geometry()?;
        g.validate()?;
        if !offset.is_multiple_of(g.sector as u64)
            || !bytes.len().is_multiple_of(g.sector)
            || !(bytes.as_ptr() as usize).is_multiple_of(g.alignment)
            || offset
                .checked_add(bytes.len() as u64)
                .is_none_or(|end| end > g.capacity)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unaligned or out-of-range native request",
            ));
        }
        Ok(())
    }
}
impl SectorDevice for NativeFile {
    fn geometry(&mut self) -> io::Result<Geometry> {
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "native descriptor I/O requires macOS or Windows",
            ))
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            let (g, binding) = query(&self.file)?;
            if binding != self.binding {
                return Err(io::Error::other("opened native object binding changed"));
            }
            Ok(g)
        }
    }

    fn read_aligned(&mut self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
        self.range(offset, bytes)?;
        self.file.seek(SeekFrom::Start(offset))?;
        let n = self.file.read(bytes)?;
        if n != bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "short aligned native read",
            ));
        }
        Ok(())
    }
    fn write_aligned(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        self.range(offset, bytes)?;
        self.file.seek(SeekFrom::Start(offset))?;
        let n = self.file.write(bytes)?;
        if n != bytes.len() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "short aligned native write; destination incomplete",
            ));
        }
        Ok(())
    }
    fn synchronize(&mut self) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            // Raw IOMedia descriptors use the disk synchronization ioctl. Rust's
            // Apple File::sync_all uses F_FULLFSYNC, a filesystem fcntl operation.
            // Zero offset/length/options requests the whole medium, without a barrier-only shortcut.
            let request = DiskSynchronize {
                offset: 0,
                length: 0,
                options: 0,
                reserved: [0; 4],
            };
            // SAFETY: retained disk descriptor, initialized repr(C) disk.h input.
            // The SDK ABI is also checked by tools/native/darwin_disk_abi.c.
            if unsafe { libc::ioctl(self.file.as_raw_fd(), 0x80186416, &request) } != 0 {
                let error = io::Error::last_os_error();
                return Err(io::Error::new(
                    error.kind(),
                    format!("native raw-cache synchronization failed: {error}"),
                ));
            }
            Ok(())
        }
        #[cfg(not(target_os = "macos"))]
        self.file.sync_all()
    }
}
#[cfg(target_os = "macos")]
#[repr(C)]
struct DiskSynchronize {
    offset: u64,
    length: u64,
    options: u32,
    reserved: [u8; 4],
}
#[cfg(target_os = "macos")]
fn query(file: &File) -> io::Result<(Geometry, Binding)> {
    use std::os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt},
    };
    let metadata = file.metadata()?;
    if !metadata.file_type().is_char_device() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "native I/O needs a retained raw descriptor",
        ));
    }
    let mut sector = 0_u32;
    let mut count = 0_u64;
    // SAFETY: live retained descriptor and correctly sized Darwin disk.h outputs.
    if unsafe { libc::ioctl(file.as_raw_fd(), 0x40046418, &mut sector) } != 0
        || unsafe { libc::ioctl(file.as_raw_fd(), 0x40086419, &mut count) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let capacity = count
        .checked_mul(sector as u64)
        .ok_or_else(|| io::Error::other("native capacity overflow"))?;
    Ok((
        Geometry {
            capacity,
            sector: sector as usize,
            alignment: 65536,
        },
        (metadata.dev(), metadata.ino(), metadata.rdev()),
    ))
}
#[cfg(windows)]
fn query(file: &File) -> io::Result<(Geometry, Binding)> {
    use std::{os::windows::io::AsRawHandle, ptr};
    use windows_sys::Win32::{
        Storage::FileSystem::{FILE_TYPE_DISK, GetFileType},
        System::IO::DeviceIoControl,
    };
    fn control<const N: usize>(file: &File, code: u32) -> io::Result<[u8; N]> {
        let mut out = [0; N];
        let mut returned = 0;
        // SAFETY: fixed initialized byte buffer, explicit capacity, no input/overlapped operation.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                code,
                ptr::null(),
                0,
                out.as_mut_ptr().cast(),
                N as u32,
                &mut returned,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            let error = io::Error::last_os_error();
            return Err(io::Error::new(
                error.kind(),
                format!("native control {code:#x} failed: {error}"),
            ));
        }
        if returned as usize != N {
            return Err(io::Error::other(
                "unexpected native geometry response length",
            ));
        }
        Ok(out)
    }
    // SAFETY: GetFileType borrows this retained descriptor; pipes and consoles reject before I/O.
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "native I/O requires a disk descriptor",
        ));
    }
    let capacity = i64::from_ne_bytes(control::<8>(file, 0x7405c)?);
    if capacity <= 0 {
        return Err(io::Error::other("invalid native disk capacity"));
    }
    let disk = control::<24>(file, 0x70000)?;
    let sector = u32::from_ne_bytes(disk[20..24].try_into().unwrap());
    let number = control::<12>(file, 0x2d1080)?;
    let binding = [
        u32::from_ne_bytes(number[..4].try_into().unwrap()),
        u32::from_ne_bytes(number[4..8].try_into().unwrap()),
        u32::from_ne_bytes(number[8..12].try_into().unwrap()),
    ];
    if binding[0] != 7 || !matches!(binding[2], 0 | u32::MAX) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "native I/O requires a whole disk descriptor (kind {:#x}, partition {:#x})",
                binding[0], binding[2]
            ),
        ));
    }
    Ok((
        Geometry {
            capacity: capacity as u64,
            sector: sector as usize,
            alignment: 65536,
        },
        binding,
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn disk_synchronize_layout_matches_darwin_disk_header() {
        assert_eq!(std::mem::size_of::<DiskSynchronize>(), 24);
        assert_eq!(std::mem::align_of::<DiskSynchronize>(), 8);
        assert_eq!(std::mem::offset_of!(DiskSynchronize, options), 16);
        assert_eq!(std::mem::offset_of!(DiskSynchronize, reserved), 20);
    }
    #[test]
    fn ordinary_file_is_not_a_native_disk_capability() {
        let f = tempfile::tempfile().unwrap();
        f.set_len(8192).unwrap();
        assert!(NativeFile::from_opened(f, 8192).is_err());
    }
}
