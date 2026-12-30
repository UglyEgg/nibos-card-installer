//! Byte I/O over an already authorized, owned sector device. No discovery, paths or elevation.
use std::io::{self, Read, Seek, SeekFrom, Write};
const CHUNK: usize = 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub capacity: u64,
    pub sector: usize,
    pub alignment: usize,
}
impl Geometry {
    pub(crate) fn validate(self) -> io::Result<()> {
        if self.capacity == 0
            || !(512..=65536).contains(&self.sector)
            || !self.sector.is_power_of_two()
            || !self.capacity.is_multiple_of(self.sector as u64)
            || self.alignment < self.sector
            || self.alignment > 65536
            || !self.alignment.is_power_of_two()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported sector geometry",
            ));
        }
        Ok(())
    }
}
/// Backend methods perform an entire aligned request or return an error, without
/// retrying a partial raw transfer at an unaligned offset. Admission/identity/claims
/// are the producer's responsibility; geometry alone is not insertion authority.
pub trait SectorDevice {
    fn geometry(&mut self) -> io::Result<Geometry>;
    fn read_aligned(&mut self, offset: u64, bytes: &mut [u8]) -> io::Result<()>;
    fn write_aligned(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()>;
    fn synchronize(&mut self) -> io::Result<()>;
}
/// A terminal operation on the same retained device. The producer must already
/// have admitted, unmounted and synchronized the medium. Implementations must
/// not resolve a path, eject a parent bus, retry or fall back to another target.
pub trait EjectDevice: SectorDevice {
    fn eject(self) -> io::Result<()>;
}
struct Buffer {
    storage: Vec<u8>,
    start: usize,
}
impl Buffer {
    fn new(alignment: usize) -> Self {
        let storage = vec![0; CHUNK + alignment - 1];
        let start = (alignment - (storage.as_ptr() as usize % alignment)) % alignment;
        Self { storage, start }
    }
    fn bytes(&mut self, size: usize) -> &mut [u8] {
        &mut self.storage[self.start..self.start + size]
    }
}
/// Keeps one backend and never reopens it. No Clone, serialization or handle export.
/// Unaligned writes preserve bytes outside the requested range by sector RMW.
/// A backend failure or geometry change invalidates this object permanently.
pub struct SectorIo<D: SectorDevice> {
    device: D,
    geometry: Geometry,
    position: u64,
    buffer: Buffer,
    valid: bool,
}
impl<D: SectorDevice> SectorIo<D> {
    pub fn new(mut device: D) -> io::Result<Self> {
        let geometry = device.geometry()?;
        geometry.validate()?;
        Ok(Self {
            device,
            geometry,
            position: 0,
            buffer: Buffer::new(geometry.alignment),
            valid: true,
        })
    }
    pub fn geometry(&self) -> Geometry {
        self.geometry
    }
    /// Recheck the retained device without reading or mutating its contents.
    pub fn revalidate(&mut self) -> io::Result<()> {
        self.verify()
    }
    pub fn capacity(&self) -> u64 {
        self.geometry.capacity
    }
    fn verify(&mut self) -> io::Result<()> {
        if !self.valid {
            return Err(io::Error::other("sector device invalidated"));
        }
        match self.device.geometry() {
            Ok(g) if g == self.geometry => Ok(()),
            Ok(_) => {
                self.valid = false;
                Err(io::Error::other("sector geometry changed"))
            }
            Err(e) => {
                self.valid = false;
                Err(e)
            }
        }
    }
    fn failed<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        if result.is_err() {
            self.valid = false;
        }
        result
    }
    /// Cleanup can attempt synchronization after invalidation; it never restores validity.
    pub fn synchronize_incomplete(&mut self) -> io::Result<()> {
        self.device.synchronize()
    }
}
impl<D: EjectDevice> SectorIo<D> {
    /// Consume the capability on success or failure. A failed/changed adapter
    /// cannot eject, and an ejected medium cannot be used for subsequent I/O.
    pub fn eject(mut self) -> io::Result<()> {
        self.verify()?;
        self.device.eject()
    }
}
impl<D: SectorDevice> Read for SectorIo<D> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.verify()?;
        let total = (self.geometry.capacity - self.position).min(out.len() as u64) as usize;
        let mut done = 0;
        while done < total {
            let sector = self.geometry.sector;
            let inside = (self.position % sector as u64) as usize;
            let offset = self.position - inside as u64;
            let (block, take) = if inside != 0 || total - done < sector {
                (sector, (sector - inside).min(total - done))
            } else {
                let n = ((total - done).min(CHUNK) / sector) * sector;
                (n, n)
            };
            let result = self.device.read_aligned(offset, self.buffer.bytes(block));
            self.failed(result)?;
            out[done..done + take]
                .copy_from_slice(&self.buffer.bytes(block)[inside..inside + take]);
            done += take;
            self.position += take as u64;
        }
        self.verify()?;
        Ok(total)
    }
}
impl<D: SectorDevice> Write for SectorIo<D> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        self.verify()?;
        if self
            .position
            .checked_add(input.len() as u64)
            .is_none_or(|end| end > self.geometry.capacity)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "write exceeds sector device capacity",
            ));
        }
        let mut done = 0;
        while done < input.len() {
            let sector = self.geometry.sector;
            let inside = (self.position % sector as u64) as usize;
            let offset = self.position - inside as u64;
            let (block, take) = if inside != 0 || input.len() - done < sector {
                (sector, (sector - inside).min(input.len() - done))
            } else {
                let n = ((input.len() - done).min(CHUNK) / sector) * sector;
                (n, n)
            };
            if take != block {
                let result = self.device.read_aligned(offset, self.buffer.bytes(block));
                self.failed(result)?;
            }
            self.buffer.bytes(block)[inside..inside + take]
                .copy_from_slice(&input[done..done + take]);
            let result = self.device.write_aligned(offset, self.buffer.bytes(block));
            self.failed(result)?;
            done += take;
            self.position += take as u64;
        }
        self.verify()?;
        Ok(input.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.verify()?;
        let result = self.device.synchronize();
        self.failed(result)?;
        self.verify()
    }
}
impl<D: SectorDevice> Seek for SectorIo<D> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.verify()?;
        let next = match from {
            SeekFrom::Start(p) => p as i128,
            SeekFrom::Current(n) => self.position as i128 + n as i128,
            SeekFrom::End(n) => self.geometry.capacity as i128 + n as i128,
        };
        if next < 0 || next > self.geometry.capacity as i128 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek exceeds sector device capacity",
            ));
        }
        self.position = next as u64;
        Ok(self.position)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};
    struct State {
        bytes: Vec<u8>,
        geometry: Geometry,
        fail: bool,
        syncs: usize,
        ejects: usize,
        drops: usize,
    }
    struct Strict(Rc<RefCell<State>>);
    impl Drop for Strict {
        fn drop(&mut self) {
            self.0.borrow_mut().drops += 1;
        }
    }
    impl EjectDevice for Strict {
        fn eject(self) -> io::Result<()> {
            let mut state = self.0.borrow_mut();
            state.ejects += 1;
            if state.fail {
                Err(io::Error::other("reader does not support eject"))
            } else {
                Ok(())
            }
        }
    }
    impl Strict {
        fn check(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
            let state = self.0.borrow();
            assert_eq!(offset % state.geometry.sector as u64, 0);
            assert_eq!(bytes.len() % state.geometry.sector, 0);
            assert_eq!(bytes.as_ptr() as usize % state.geometry.alignment, 0);
            if state.fail {
                return Err(io::Error::other("injected device error"));
            }
            Ok(())
        }
    }
    impl SectorDevice for Strict {
        fn geometry(&mut self) -> io::Result<Geometry> {
            Ok(self.0.borrow().geometry)
        }
        fn read_aligned(&mut self, offset: u64, bytes: &mut [u8]) -> io::Result<()> {
            self.check(offset, bytes)?;
            bytes.copy_from_slice(
                &self.0.borrow().bytes[offset as usize..offset as usize + bytes.len()],
            );
            Ok(())
        }
        fn write_aligned(&mut self, offset: u64, bytes: &[u8]) -> io::Result<()> {
            self.check(offset, bytes)?;
            self.0.borrow_mut().bytes[offset as usize..offset as usize + bytes.len()]
                .copy_from_slice(bytes);
            Ok(())
        }
        fn synchronize(&mut self) -> io::Result<()> {
            let mut s = self.0.borrow_mut();
            s.syncs += 1;
            if s.fail {
                Err(io::Error::other("injected sync error"))
            } else {
                Ok(())
            }
        }
    }
    fn fixture(sector: usize) -> (SectorIo<Strict>, Rc<RefCell<State>>) {
        let state = Rc::new(RefCell::new(State {
            bytes: (0..CHUNK * 2).map(|n| (n % 251) as u8).collect(),
            geometry: Geometry {
                capacity: (CHUNK * 2) as u64,
                sector,
                alignment: 65536,
            },
            fail: false,
            syncs: 0,
            ejects: 0,
            drops: 0,
        }));
        (SectorIo::new(Strict(state.clone())).unwrap(), state)
    }
    #[test]
    fn eject_consumes_the_same_capability_without_retry_or_extra_io() {
        for fail in [false, true] {
            let (io, state) = fixture(512);
            let before = state.borrow().bytes.clone();
            state.borrow_mut().fail = fail;
            let result = io.eject();
            assert_eq!(result.is_err(), fail);
            let state = state.borrow();
            assert_eq!(state.ejects, 1);
            assert_eq!(state.drops, 1);
            assert_eq!(state.syncs, 0);
            assert_eq!(state.bytes, before);
        }
    }
    #[test]
    fn eject_rejects_changed_or_previously_invalidated_capabilities() {
        for poisoned in [false, true] {
            let (mut io, state) = fixture(512);
            if poisoned {
                state.borrow_mut().fail = true;
                assert!(io.write_all(&[42; 512]).is_err());
                state.borrow_mut().fail = false;
            } else {
                state.borrow_mut().geometry.capacity /= 2;
            }
            assert!(io.eject().is_err());
            let state = state.borrow();
            assert_eq!(state.ejects, 0);
            assert_eq!(state.drops, 1);
        }
    }
    #[test]
    fn byte_ranges_cross_sector_boundaries_without_changing_neighbors() {
        for sector in [512, 4096] {
            let (mut io, state) = fixture(sector);
            let mut expected = state.borrow().bytes.clone();
            for (offset, size) in [
                (0, 1),
                (511, 521),
                (4095, 4098),
                (CHUNK - 17, CHUNK + 9),
                (CHUNK * 2 - 7, 7),
            ] {
                let data = vec![83; size];
                expected[offset..offset + size].copy_from_slice(&data);
                io.seek(SeekFrom::Start(offset as u64)).unwrap();
                io.write_all(&data).unwrap();
            }
            io.flush().unwrap();
            assert_eq!(state.borrow().bytes, expected);
            io.rewind().unwrap();
            let mut observed = Vec::new();
            io.read_to_end(&mut observed).unwrap();
            assert_eq!(observed, expected);
            assert_eq!(state.borrow().syncs, 1);
        }
    }
    #[test]
    fn invalid_ranges_are_rejected_before_mutation_and_do_not_poison_valid_resource() {
        let (mut io, state) = fixture(512);
        let original = state.borrow().bytes.clone();
        io.seek(SeekFrom::End(-2)).unwrap();
        assert!(io.write_all(&[1; 3]).is_err());
        assert!(io.seek(SeekFrom::End(1)).is_err());
        assert!(io.seek(SeekFrom::Current(i64::MIN)).is_err());
        io.rewind().unwrap();
        let mut first = [0];
        io.read_exact(&mut first).unwrap();
        assert_eq!(state.borrow().bytes, original);
    }
    #[test]
    fn backend_failure_and_geometry_changes_have_sticky_invalidation() {
        for geometry in [false, true] {
            let (mut io, state) = fixture(512);
            if geometry {
                state.borrow_mut().geometry.capacity -= 512;
            } else {
                state.borrow_mut().fail = true;
            }
            assert!(io.write_all(&[1]).is_err());
            state.borrow_mut().fail = false;
            state.borrow_mut().geometry.capacity = (CHUNK * 2) as u64;
            assert!(io.read(&mut [0]).is_err());
            assert!(io.flush().is_err());
            io.synchronize_incomplete().unwrap();
            assert!(io.write_all(&[2]).is_err());
        }
    }
    #[test]
    fn unsupported_geometry_never_constructs_an_adapter() {
        for g in [
            Geometry {
                capacity: 0,
                sector: 512,
                alignment: 512,
            },
            Geometry {
                capacity: 4096,
                sector: 513,
                alignment: 1024,
            },
            Geometry {
                capacity: 4097,
                sector: 512,
                alignment: 512,
            },
            Geometry {
                capacity: 4096,
                sector: 4096,
                alignment: 512,
            },
        ] {
            assert!(g.validate().is_err());
        }
    }
}
