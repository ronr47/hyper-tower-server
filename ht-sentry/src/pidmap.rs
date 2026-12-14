use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct ProcOwner {
    pub pid: u32,
    /// The name that the process gives itself. Only for display.
    pub comm: String,
    /// The file that it runs, or `None` if the kernel does not tell us.
    pub exe: Option<String>,
}

/// Scans `/proc/<pid>/fd` of the processes we may look into, to map `socket:[inode]` -> `ProcOwner`.
pub fn build_inode_pid_map() -> HashMap<u64, ProcOwner> {
    let mut map = HashMap::new();
    let Ok(proc_entries) = fs::read_dir("/proc") else {
        return map;
    };

    for entry in proc_entries.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };

        let proc_dir = entry.path();
        let fd_dir = proc_dir.join("fd");
        let Ok(fds) = fs::read_dir(&fd_dir) else {
            continue;
        };

        let mut owner_cache: Option<ProcOwner> = None;

        for fd in fds.flatten() {
            let Ok(link) = fs::read_link(fd.path()) else {
                continue;
            };
            let link_str = link.to_string_lossy();
            if let Some(rest) = link_str.strip_prefix("socket:[") {
                if let Some(num_str) = rest.strip_suffix(']') {
                    if let Ok(inode) = num_str.parse::<u64>() {
                        let owner =
                            owner_cache.get_or_insert_with(|| read_proc_owner(pid, &proc_dir));
                        map.insert(inode, owner.clone());
                    }
                }
            }
        }
    }

    map
}

/// A process chooses its own name, which could otherwise control the terminal, or add lines
/// to the log and the allowlist.
pub fn printable(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() {
                char::REPLACEMENT_CHARACTER
            } else {
                c
            }
        })
        .collect()
}

fn read_proc_owner(pid: u32, proc_dir: &Path) -> ProcOwner {
    let comm = fs::read_to_string(proc_dir.join("comm"))
        .map(|s| printable(s.trim_end_matches('\n')))
        .unwrap_or_else(|_| "unknown".into());

    let exe = fs::read_link(proc_dir.join("exe"))
        .map(|p| printable(&p.to_string_lossy()))
        .ok();

    ProcOwner { pid, comm, exe }
}
