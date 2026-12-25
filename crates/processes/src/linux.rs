use crate::{About, Memory, Pressure, checked};
use std::os::unix::fs::MetadataExt;
use std::{fs, io, mem};

pub fn all() -> io::Result<Vec<i32>> {
    let mut pids = Vec::new();
    for entry in fs::read_dir("/proc")? {
        let name = entry?.file_name();
        pids.extend(name.to_str().and_then(|name| name.parse::<i32>().ok()));
    }
    Ok(pids)
}

pub fn about(pid: i32) -> Option<About> {
    let folder = format!("/proc/{pid}");
    let source = fs::read(format!("{folder}/stat")).ok()?;
    // The name stands in parentheses and can have some itself.
    let from = source.iter().position(|byte| *byte == b'(')? + 1;
    let to = source.iter().rposition(|byte| *byte == b')')?;
    let rest = std::str::from_utf8(source.get(to + 1..)?).ok()?;
    let mut fields = rest.split_ascii_whitespace();
    let state = fields.next()?;
    if matches!(state, "Z" | "X" | "x") {
        return None;
    }
    Some(About {
        name: source.get(from..to)?.to_vec(),
        parent: fields.next()?.parse().ok()?,
        user: fs::metadata(folder).ok()?.uid(),
        // The 22nd field of all.
        started: fields.nth(17)?.parse().ok()?,
        is_halted: matches!(state, "T" | "t"),
    })
}

/// The value of a line such as `VmSwap:   12 kB`, in bytes.
fn size(source: &str, name: &str) -> Option<u64> {
    let rest = source
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?;
    let number: u64 = rest.split_ascii_whitespace().next()?.parse().ok()?;
    Some(number * 1024)
}

pub fn footprint(pid: i32) -> Option<u64> {
    let source = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let sizes = ["RssAnon", "RssShmem", "VmSwap"].map(|name| size(&source, name));
    sizes.into_iter().sum()
}

/// The kernel names no level, so the share that is available decides.
pub fn memory() -> io::Result<Memory> {
    let source = fs::read_to_string("/proc/meminfo")?;
    let sizes = size(&source, "MemAvailable").zip(size(&source, "MemTotal"));
    let (available, total) = sizes.ok_or(io::ErrorKind::InvalidData)?;
    Ok(Memory {
        pressure: Pressure::Normal,
        available: u32::try_from(available * 100 / total.max(1)).map_err(io::Error::other)?,
    })
}

pub fn total_memory() -> io::Result<u64> {
    let source = fs::read_to_string("/proc/meminfo")?;
    size(&source, "MemTotal").ok_or_else(|| io::ErrorKind::InvalidData.into())
}

pub fn keep_stack_in_ram() -> io::Result<()> {
    let mut attributes = mem::MaybeUninit::<libc::pthread_attr_t>::zeroed();
    let (mut from, mut size) = (std::ptr::null_mut(), 0);
    // SAFETY: the first call fills the attributes in, and only then are they read and given back. mlock says no for an
    // address that is not ours.
    unsafe {
        let own = libc::pthread_self();
        checked(libc::pthread_getattr_np(own, attributes.as_mut_ptr()))?;
        let found = libc::pthread_attr_getstack(attributes.as_ptr(), &mut from, &mut size);
        libc::pthread_attr_destroy(attributes.as_mut_ptr());
        checked(found)?;
        checked(libc::mlock(from, size))
    }
}
