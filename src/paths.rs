use super::*;
use std::path::Component;
use std::sync::atomic::{AtomicBool, Ordering};
pub static SHOW: AtomicBool = AtomicBool::new(false);
pub const LIMIT: u64 = 64 * 1024 * 1024;

pub fn display(path: &Path) -> String {
    if SHOW.load(Ordering::Relaxed) || !path.is_absolute() {
        return path.display().to_string();
    }
    let vars = [
        ("APPDATA", "%APPDATA%"),
        ("LOCALAPPDATA", "%LOCALAPPDATA%"),
        ("USERPROFILE", "$HOME"),
        ("HOME", "$HOME"),
    ];
    let roots = env::current_dir().ok().map(|p| (p, ".")).into_iter().chain(
        vars.into_iter()
            .filter_map(|(key, label)| env::var_os(key).map(|v| (PathBuf::from(v), label))),
    );
    if let Some((base, label)) = roots
        .filter(|(base, _)| path.starts_with(base))
        .max_by_key(|(base, _)| base.components().count())
    {
        let rel = path.strip_prefix(base).unwrap();
        return format!(
            "{label}/{}",
            rel.to_string_lossy().replace(char::from(92), "/")
        );
    }
    let key = Sha256::digest(path.as_os_str().as_encoded_bytes());
    format!("<path-{:02x}{:02x}{:02x}>", key[0], key[1], key[2])
}

fn linked(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}
pub fn validate(path: &Path) -> Result<()> {
    for c in path.components() {
        ensure!(c != Component::ParentDir, "parent traversal rejected");
        #[cfg(windows)]
        match c {
            Component::Prefix(p) => ensure!(
                matches!(p.kind(), std::path::Prefix::Disk(_)) && path.is_absolute(),
                "local absolute drive required"
            ),
            Component::RootDir => ensure!(path.is_absolute(), "drive-relative path rejected"),
            Component::Normal(n) => {
                let s = n.to_string_lossy();
                ensure!(
                    !s.ends_with([' ', '.']) && !s.contains(':'),
                    "unsafe Windows path"
                )
            }
            _ => (),
        }
    }
    Ok(())
}
// Check each ancestor before querying its children, including the root itself.
pub fn checked(path: &Path) -> Result<Option<PathBuf>> {
    validate(path)?;
    let absolute = env::current_dir()?.join(path);
    let mut current = PathBuf::new();
    for c in absolute.components() {
        current.push(c);
        if matches!(
            c,
            Component::Prefix(_) | Component::RootDir | Component::CurDir
        ) {
            continue;
        }
        match fs::symlink_metadata(&current) {
            Ok(m) if linked(&m) => return Ok(None),
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(Some(dunce::canonicalize(current)?))
}
pub fn existing(path: &Path) -> Result<PathBuf> {
    checked(path)?.context("missing path or linked ancestor")
}
pub fn relative(path: &Path) -> Result<()> {
    validate(path)?;
    ensure!(
        !path.as_os_str().is_empty()
            && path.components().all(|c| matches!(c, Component::Normal(_))),
        "expected a relative entry"
    );
    Ok(())
}
pub fn within(root: &Path, rel: &Path) -> Result<PathBuf> {
    relative(rel)?;
    let mut path = root.to_owned();
    for part in rel {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(m) => ensure!(
                !linked(&m) && dunce::canonicalize(&path)?.starts_with(root),
                "entry escapes root"
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(root.join(rel))
}
pub fn entries(root: &Path, scan: bool) -> Result<(Vec<PathBuf>, bool)> {
    let mut oversized = false;
    let mut result = vec![];
    let mut stack = vec![(root.to_owned(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            let m = fs::symlink_metadata(&path)?;
            if linked(&m) || !(m.is_file() || m.is_dir()) {
                ensure!(scan, "cannot snapshot links or special files");
                continue;
            }
            if scan && m.is_file() && m.len() > LIMIT {
                oversized = true;
                println!("Skipped oversized slot (>64 MiB) {}", display(&path));
                continue;
            }
            if m.is_dir() && (!scan || depth + 1 < 3) {
                stack.push((path.clone(), depth + 1))
            }
            result.push(path.strip_prefix(root)?.to_owned())
        }
    }
    result.sort();
    Ok((result, oversized))
}
