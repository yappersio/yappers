//! Bounded raw-seed I/O with no-replace publication and durable parent metadata.
//! Both supported identities have the existing exact 32-byte private seed form;
//! published keys and nonregular files are never replaced. Unpublished short scratch files
//! can be retried only before any data image exists.

use super::{HostError, io, platform};
use hub_crypto::mailbox::{MailboxSigningKey, MailboxSigningSeed};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};

fn read(path: &Path) -> Result<Option<MailboxSigningSeed>, HostError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() && meta.len() == 32 => {}
        Ok(_) => return Err(HostError::InvalidIdentity(path.to_path_buf())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io(path, e)),
    }
    let mut file = File::open(path).map_err(|e| io(path, e))?;
    let mut seed = MailboxSigningSeed::new([0; 32]);
    match file.read_exact(seed.as_mut_slice()) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(HostError::InvalidIdentity(path.to_path_buf()));
        }
        Err(e) => return Err(io(path, e)),
    }
    let mut extra = [0; 1];
    if file.read(&mut extra).map_err(|e| io(path, e))? != 0 {
        return Err(HostError::InvalidIdentity(path.to_path_buf()));
    }
    Ok(Some(seed))
}

pub(super) fn load(
    directory: &Path,
    name: &str,
    fresh: bool,
) -> Result<MailboxSigningKey, HostError> {
    let path = directory.join(name);
    let pending = directory.join(format!(".{name}.pending"));
    if let Some(seed) = read(&path)? {
        return finish_existing(directory, &pending, seed);
    }
    if !fresh {
        return Err(HostError::MissingIdentity(path));
    }
    if fs::symlink_metadata(&pending)
        .is_ok_and(|meta| meta.file_type().is_file() && meta.len() < 32)
    {
        fs::remove_file(&pending).map_err(|error| io(&pending, error))?;
        platform::sync_parent(directory).map_err(|error| io(directory, error))?;
    }
    let seed = match read(&pending)? {
        Some(seed) => seed,
        None => {
            let mut seed = MailboxSigningSeed::new([0; 32]);
            getrandom::fill(seed.as_mut_slice()).map_err(HostError::Entropy)?;
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&pending).map_err(|e| io(&pending, e))?;
            file.write_all(seed.as_ref()).map_err(|e| io(&pending, e))?;
            file.sync_all().map_err(|e| io(&pending, e))?;
            seed
        }
    };
    // A valid pending key may predate a crash. Flush it again before publication.
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pending)
        .and_then(|file| file.sync_all())
        .map_err(|e| io(&pending, e))?;
    match platform::publish(&pending, &path) {
        Ok(()) => {
            platform::sync_parent(directory).map_err(|e| io(directory, e))?;
            Ok(MailboxSigningKey::from_seed(seed))
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let seed = read(&path)?.ok_or(HostError::InvalidIdentity(path))?;
            finish_existing(directory, &pending, seed)
        }
        Err(e) => Err(io(&path, e)),
    }
}

fn finish_existing(
    directory: &Path,
    pending: &Path,
    seed: MailboxSigningSeed,
) -> Result<MailboxSigningKey, HostError> {
    match fs::symlink_metadata(pending) {
        Ok(meta) if meta.file_type().is_file() => {
            fs::remove_file(pending).map_err(|error| io(pending, error))?;
        }
        Ok(_) => return Err(HostError::InvalidIdentity(pending.to_path_buf())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io(pending, error)),
    }
    platform::sync_parent(directory).map_err(|error| io(directory, error))?;
    Ok(MailboxSigningKey::from_seed(seed))
}
