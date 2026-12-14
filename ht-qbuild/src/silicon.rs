use std::fs;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub struct WorkstationSpec {
    pub hostname: String,
    pub total_cores: usize,
    pub shm_dir: Option<PathBuf>,
    pub ram_gb: usize,
}

impl WorkstationSpec {
    pub fn probe() -> Self {
        let hostname = fs::read_to_string("/etc/hostname")
            .unwrap_or_else(|_| "hyper-tower".into())
            .trim()
            .to_string();

        let total_cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(8);

        let shm_dir = private_dir(Path::new("/dev/shm/ht-qbuild-reactor"));

        let ram_gb = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|info| {
                info.lines()
                    .find(|l| l.starts_with("MemTotal:"))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|kb| kb.parse::<usize>().ok())
                    .map(|kb| kb / (1024 * 1024))
            })
            .unwrap_or(0);

        Self {
            hostname,
            total_cores,
            shm_dir,
            ram_gb,
        }
    }
}

/// /dev/shm is open to everyone, so only use a folder that belongs to this user, and keep others
/// out of it. `None` means that builds use the normal target folder.
fn private_dir(dir: &Path) -> Option<PathBuf> {
    let _ = fs::DirBuilder::new().mode(0o700).create(dir); // it may exist already
    let found = fs::symlink_metadata(dir).ok()?;
    let me = fs::metadata("/proc/self").ok()?.uid();
    if !found.is_dir() || found.uid() != me {
        return None;
    }
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).ok()?;
    Some(dir.to_path_buf())
}
