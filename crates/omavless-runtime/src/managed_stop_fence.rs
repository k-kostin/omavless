// SPDX-License-Identifier: MIT
//! One private fence from managed spawn through verified Stop, written by the
//! child owner. A successor in the same Linux boot cannot borrow that witness.

use omavless_store::{PrivateCreateOutcome, atomic_create_private, read_private_utf8};
use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const FILE: &str = "managed-stop.pending";
const BOOT_ID_BYTES: u64 = 37;

pub(crate) struct ManagedStopFence {
    path: PathBuf,
    uid: u32,
    boot: String,
    device_inode: (u64, u64),
}

struct FenceRecord {
    boot: String,
    device_inode: (u64, u64),
}

impl ManagedStopFence {
    pub(crate) fn inherited(directory: &Path, proc_root: &Path, uid: u32) -> bool {
        let path = directory.join(FILE);
        match read_fence(&path, uid) {
            Ok(None) => false,
            Ok(Some(FenceRecord { boot, .. })) => {
                boot_id(proc_root).is_none_or(|current| current == boot)
            }
            Err(()) => true,
        }
    }

    pub(crate) fn proves_current_boot(directory: &Path, proc_root: &Path, uid: u32) -> bool {
        matches!(
            (read_fence(&directory.join(FILE), uid), boot_id(proc_root)),
            (Ok(Some(record)), Some(current)) if record.boot == current
        )
    }

    pub(crate) fn arm(directory: &Path, proc_root: &Path, uid: u32) -> Result<Self, ()> {
        let path = directory.join(FILE);
        let boot = boot_id(proc_root).ok_or(())?;
        if let Some(FenceRecord {
            boot: previous,
            device_inode,
        }) = read_fence(&path, uid)?
        {
            if previous == boot {
                return Err(());
            }
            // A real kernel reboot ends the old network namespace. An older
            // boot's fence cannot authenticate any present operation.
            Self {
                path: path.clone(),
                uid,
                boot: previous,
                device_inode,
            }
            .clear()?;
        }
        if atomic_create_private(&path, boot.as_bytes(), uid).map_err(|_| ())?
            != PrivateCreateOutcome::Created
        {
            return Err(());
        }
        let Some(FenceRecord {
            boot: observed,
            device_inode,
        }) = read_fence(&path, uid)?
        else {
            return Err(());
        };
        if observed != boot {
            return Err(());
        }
        Ok(Self {
            path,
            uid,
            boot,
            device_inode,
        })
    }

    pub(crate) fn clear(&self) -> Result<(), ()> {
        let Some(FenceRecord { boot, device_inode }) = read_fence(&self.path, self.uid)? else {
            return Err(());
        };
        if boot != self.boot || device_inode != self.device_inode {
            return Err(());
        }
        fs::remove_file(&self.path).map_err(|_| ())?;
        sync_directory(self.path.parent().ok_or(())?)
    }
}

fn sync_directory(path: &Path) -> Result<(), ()> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|_| ())
}

fn read_fence(path: &Path, uid: u32) -> Result<Option<FenceRecord>, ()> {
    let metadata = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(metadata) => metadata,
        Err(_) => return Err(()),
    };
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.mode() & 0o7777 != 0o600
        || metadata.uid() != uid
        || metadata.len() != BOOT_ID_BYTES
    {
        return Err(());
    }
    let boot = read_private_utf8(path, uid).map_err(|_| ())?;
    if !valid_boot_id(&boot) {
        return Err(());
    }
    let identity = (metadata.dev(), metadata.ino());
    let after = fs::symlink_metadata(path).map_err(|_| ())?;
    if (after.dev(), after.ino()) != identity {
        return Err(());
    }
    Ok(Some(FenceRecord {
        boot,
        device_inode: identity,
    }))
}

fn boot_id(proc_root: &Path) -> Option<String> {
    let mut value = String::new();
    File::open(proc_root.join("sys/kernel/random/boot_id"))
        .ok()?
        .take(BOOT_ID_BYTES + 1)
        .read_to_string(&mut value)
        .ok()?;
    valid_boot_id(&value).then_some(value)
}

fn valid_boot_id(value: &str) -> bool {
    value.len() as u64 == BOOT_ID_BYTES
        && value.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            36 => byte == b'\n',
            _ => byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase(),
        })
}
