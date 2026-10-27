//! Test storage separates volatile writes from the last successful durable sync.

#![allow(clippy::unwrap_used)]

use redb::StorageBackend;
use std::{
    io,
    sync::{Arc, Mutex},
};

#[derive(Debug)]
struct Image {
    volatile: Vec<u8>,
    durable: Vec<u8>,
    powered: bool,
    fail_sync: bool,
}

/// Shared test image survives loss of the database and backend handles.
#[derive(Clone, Debug)]
pub(crate) struct PowerLossBackend(Arc<Mutex<Image>>);

impl PowerLossBackend {
    pub(crate) fn new(bytes: Vec<u8>) -> Self {
        Self(Arc::new(Mutex::new(Image {
            durable: bytes.clone(),
            volatile: bytes,
            powered: true,
            fail_sync: false,
        })))
    }

    /// All following I/O, including a graceful redb Drop, fails after the cut.
    pub(crate) fn cut_power(&self) {
        self.0.lock().unwrap().powered = false;
    }

    pub(crate) fn durable_image(&self) -> Vec<u8> {
        self.0.lock().unwrap().durable.clone()
    }

    pub(crate) fn fail_next_sync(&self) {
        self.0.lock().unwrap().fail_sync = true;
    }

    fn image(&self) -> io::Result<std::sync::MutexGuard<'_, Image>> {
        let image = self
            .0
            .lock()
            .map_err(|_| io::Error::other("test disk poisoned"))?;
        if !image.powered {
            return Err(io::Error::other("simulated power loss"));
        }
        Ok(image)
    }
}

impl StorageBackend for PowerLossBackend {
    fn len(&self) -> io::Result<u64> {
        u64::try_from(self.image()?.volatile.len()).map_err(|_| io::ErrorKind::InvalidInput.into())
    }

    fn read(&self, offset: u64, output: &mut [u8]) -> io::Result<()> {
        let image = self.image()?;
        let start = usize::try_from(offset).map_err(|_| io::ErrorKind::InvalidInput)?;
        let end = start
            .checked_add(output.len())
            .ok_or(io::ErrorKind::InvalidInput)?;
        output.copy_from_slice(
            image
                .volatile
                .get(start..end)
                .ok_or(io::ErrorKind::UnexpectedEof)?,
        );
        Ok(())
    }

    fn write(&self, offset: u64, bytes: &[u8]) -> io::Result<()> {
        let mut image = self.image()?;
        let start = usize::try_from(offset).map_err(|_| io::ErrorKind::InvalidInput)?;
        let end = start
            .checked_add(bytes.len())
            .ok_or(io::ErrorKind::InvalidInput)?;
        if end > image.volatile.len() {
            image.volatile.resize(end, 0);
        }
        image
            .volatile
            .get_mut(start..end)
            .ok_or(io::ErrorKind::InvalidInput)?
            .copy_from_slice(bytes);
        Ok(())
    }

    fn set_len(&self, length: u64) -> io::Result<()> {
        self.image()?.volatile.resize(
            usize::try_from(length).map_err(|_| io::ErrorKind::InvalidInput)?,
            0,
        );
        Ok(())
    }

    fn sync_data(&self) -> io::Result<()> {
        let mut image = self.image()?;
        if std::mem::take(&mut image.fail_sync) {
            return Err(io::Error::other("simulated sync failure"));
        }
        image.durable = image.volatile.clone();
        Ok(())
    }
}

#[test]
fn power_cut_discards_every_write_and_resize_after_the_last_successful_sync() {
    let backend = PowerLossBackend::new(Vec::new());
    backend.write(0, b"durable").unwrap();
    backend.sync_data().unwrap();
    backend.write(0, b"changed").unwrap();
    backend.set_len(99).unwrap();
    backend.cut_power();
    assert!(backend.sync_data().is_err());
    assert_eq!(backend.durable_image(), b"durable");
}
