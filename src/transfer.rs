use super::*;
type Tree = BTreeMap<PathBuf, Option<String>>;
pub(super) fn tree(root: &Path) -> Result<Tree> {
    files(root)?
        .into_iter()
        .map(|rel| {
            let p = root.join(&rel);
            let digest = p.is_file().then(|| hash(&p)).transpose()?;
            Ok((rel, digest))
        })
        .collect()
}
fn verify_copy(p: &Path, expected: &str, backup: &Path) -> Result<()> {
    ensure!(
        hash(p)? == expected,
        "SHA-256 mismatch at {}. Backup {}",
        display(p),
        display(backup)
    );
    Ok(())
}
fn copy(src: &Path, dst: &Path, digest: &str, backup: &Path, slot: bool) -> Result<()> {
    let parent = dst.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    ensure!(existing(parent)? == parent, "redirected write");
    let mut tmp = tempfile::NamedTempFile::new_in(raw(parent)?)?;
    use std::io::Read;
    let file = fs::File::open(existing(src)?)?;
    let size = file.metadata()?.len();
    ensure!(!slot || size <= LIMIT, "slot exceeds 64 MiB");
    ensure!(
        io::copy(&mut file.take(size), &mut tmp)? == size,
        "source changed"
    );
    tmp.as_file().sync_all()?;
    verify_copy(&temp_path(parent, &tmp)?, digest, backup)?;
    ensure!(existing(parent)? == parent, "redirected write");
    tmp.persist(raw(parent)?.join(dst.file_name().context("missing name")?))?;
    verify_copy(dst, digest, backup)?;
    verify_copy(src, digest, backup)
}
fn mirror(src: &Path, dst: &Path, index: &Tree, backup: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for (rel, digest) in index {
        let p = within(dst, rel)?;
        match digest {
            Some(h) => copy(&within(src, rel)?, &p, h, backup, false)?,
            None => fs::create_dir_all(p)?,
        }
    }
    ensure!(tree(dst)? == *index, "snapshot mismatch");
    Ok(())
}
fn separate(a: &Path, b: &Path) -> Result<()> {
    let a = PathBuf::from(a.to_str().context("invalid path")?.to_lowercase());
    let b = PathBuf::from(b.to_str().context("invalid path")?.to_lowercase());
    ensure!(
        !a.starts_with(&b) && !b.starts_with(&a),
        "overlapping roots {} and {}",
        display(&a),
        display(&b)
    );
    Ok(())
}
fn safe_directory(path: &Path) -> Result<()> {
    if fs::symlink_metadata(path).is_ok() {
        ensure!(
            fs::symlink_metadata(path)?.is_dir() && existing(path)? == path,
            "unsafe directory {}",
            display(path)
        );
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                fs::symlink_metadata(path)?.file_attributes() & 0x400 == 0,
                "junction rejected"
            );
        }
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    destination: PathBuf,
    location: String,
    index: Tree,
}
fn location(path: &Path) -> String {
    format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()))
}
fn snapshot(cwd: &Path, dst: &Root) -> Result<PathBuf> {
    let family = cwd.join("backups").join(&dst.id);
    safe_directory(family.parent().unwrap())?;
    safe_directory(&family)?;
    fs::create_dir_all(&family)?;
    let (stamp, backup) = loop {
        let stamp = Utc::now().format("%Y%m%d-%H%M%S").to_string();
        let backup = family.join(&stamp);
        match fs::create_dir(&backup) {
            Ok(()) => break (stamp, backup),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                std::thread::sleep(std::time::Duration::from_millis(100))
            }
            Err(e) => return Err(e.into()),
        }
    };
    let backup = existing(&backup)?;
    ensure!(backup.starts_with(&family), "redirected backup");
    let index = tree(&dst.path)?;
    mirror(&dst.path, &backup.join("data"), &index, &backup)?;
    ensure!(
        tree(&dst.path)? == index,
        "destination changed during backup"
    );
    let destination = dst.path.strip_prefix(cwd).unwrap_or(&dst.path).to_owned();
    let manifest = backup.join("snapshot.json");
    let bytes = serde_json::to_vec(&Snapshot {
        destination,
        index,
        location: location(&dst.path),
    })?;
    use std::io::Write;
    let mut temp = tempfile::NamedTempFile::new_in(raw(&backup)?)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    ensure!(
        hash(&temp_path(&backup, &temp)?)? == format!("{:x}", Sha256::digest(&bytes)),
        "manifest mismatch"
    );
    temp.persist_noclobber(raw(&backup)?.join("snapshot.json"))?;
    ensure!(fs::read(manifest)? == bytes, "manifest mismatch");
    println!(
        "Backup {}\nsave-bridge restore --backup {}/{} --apply",
        display(&backup),
        dst.id,
        stamp
    );
    Ok(backup)
}
fn version_number(name: &str) -> Option<u64> {
    let digits = name.strip_prefix(['v', 'V'])?;
    let canonical = !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit());
    canonical.then(|| digits.parse().ok()).flatten()
}
/// Splits `.../<name>~<16 hex>/v<N>/<file>` into container, version and file.
fn versioned(rel: &Path) -> Option<(PathBuf, u64, PathBuf)> {
    let parts: Vec<_> = rel.iter().collect();
    let i = (1..parts.len().saturating_sub(1)).find(|&i| {
        parts[i - 1]
            .to_str()
            .and_then(|s| s.rsplit_once('~'))
            .is_some_and(|(_, h)| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
    })?;
    Some((
        parts[..i].iter().collect(),
        version_number(parts[i].to_str()?)?,
        parts[i + 1..].iter().collect(),
    ))
}
/// The game loads the highest version in a container, so migrated versions must
/// all rank above those already in `folder`. Returns how far to raise each container.
/// Nothing inside a version folder records its number.
fn raises(root: &Path, folder: &Path, slots: &[PathBuf]) -> Result<BTreeMap<PathBuf, u64>> {
    let mut lowest = BTreeMap::new();
    for (container, n, _) in slots.iter().filter_map(|p| versioned(p)) {
        let low = lowest.entry(container).or_insert(n);
        *low = n.min(*low);
    }
    let mut result = BTreeMap::new();
    for (container, low) in lowest {
        let dir = within(root, folder.join(&container).strip_prefix(root)?)?;
        let mut highest = 0;
        if dir.is_dir() {
            for entry in fs::read_dir(&dir)? {
                let name = entry?.file_name();
                highest = highest.max(name.to_str().and_then(version_number).unwrap_or(0));
            }
        }
        if highest >= low {
            let raise = (highest - low).checked_add(1).context("version overflow")?;
            println!(
                "{} already has v{highest}. Migrated versions are raised by {raise} so the game loads them.",
                display(&dir)
            );
            result.insert(container, raise);
        }
    }
    Ok(result)
}
pub(super) fn migrate(
    cwd: &Path,
    src: Root,
    dst: Root,
    profile: Option<&str>,
    target: Option<&str>,
    apply: bool,
) -> Result<()> {
    ensure!(
        !src.incomplete,
        "source files were skipped, refusing partial migration"
    );
    separate(&src.path, &dst.path)?;
    separate(&src.path, &cwd.join("backups"))?;
    separate(&dst.path, &cwd.join("backups"))?;
    ensure!(dst.path.parent().is_some(), "refusing drive root");
    let id = match profile {
        Some(s) => s,
        None => {
            ensure!(src.profiles.len() == 1, "select one source with --profile");
            src.profiles.keys().next().unwrap()
        }
    };
    let slots = src.profiles.get(id).context("unknown profile")?;
    ensure!(!slots.is_empty(), "no slots");
    let to = target.unwrap_or(id);
    let mut dst = dst;
    if dst.pattern.is_empty() && target.is_some() {
        dst.pattern = "<account_id>/saves".into()
    }
    let folder = dst.folder(to)?;
    let raises = raises(&dst.path, &folder, slots)?;
    let mut plan = vec![];
    for rel in slots {
        let a = src.folder(id)?.join(rel);
        let b = match versioned(rel) {
            Some((container, n, file)) => {
                let raise = raises.get(&container).copied().unwrap_or(0);
                let n = n.checked_add(raise).context("version overflow")?;
                folder.join(container).join(format!("v{n}")).join(file)
            }
            None => folder.join(rel),
        };
        let a = within(&src.path, a.strip_prefix(&src.path)?)?;
        let b = within(&dst.path, b.strip_prefix(&dst.path)?)?;
        let h = slot_hash(&a)?;
        println!(
            "profile={id} -> {} | {} -> {} | {} bytes SHA-256 {h}",
            if dst.pattern.is_empty() { "direct" } else { to },
            display(&a),
            display(&b),
            a.metadata()?.len()
        );
        ensure!(!b.is_dir(), "file conflicts with directory");
        plan.push((a, b, h))
    }
    if !apply {
        return Ok(());
    }
    let backup = snapshot(cwd, &dst)?;
    for (a, b, h) in plan {
        within(&dst.path, b.strip_prefix(&dst.path)?)?;
        copy(&a, &b, &h, &backup, true).with_context(|| {
            format!(
                "copy failed for {}, backup {}",
                display(&b),
                display(&backup)
            )
        })?;
    }
    Ok(())
}
pub(super) fn restore(cwd: &Path, id: &str, apply: bool) -> Result<()> {
    let (family, stamp) = id
        .split_once('/')
        .context("expected family/YYYYMMDD-HHMMSS")?;
    component(family)?;
    chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d-%H%M%S")?;
    component(stamp)?;
    let base = cwd.join("backups");
    let backup = base.join(family).join(stamp);
    safe_directory(&base)?;
    safe_directory(&base.join(family))?;
    safe_directory(&backup)?;
    let backup = existing(&backup)?;
    ensure!(backup.starts_with(&base), "backup escape");
    files(&backup)?;
    let snap: Snapshot = serde_json::from_slice(&fs::read(backup.join("snapshot.json"))?)?;
    for key in snap.index.keys() {
        relative(key)?
    }
    let data = existing(&backup.join("data"))?;
    validate(&snap.destination)?;
    ensure!(tree(&data)? == snap.index, "backup damaged");
    let raw = cwd.join(snap.destination);
    ensure!(
        fs::symlink_metadata(&raw)?.is_dir(),
        "destination missing or linked"
    );
    let dst = existing(&raw)?;
    ensure!(
        location(&dst) == snap.location,
        "destination moved or redirected"
    );
    separate(&base, &dst)?;
    let current = tree(&dst)?;
    println!("Replace {} from {}", display(&dst), display(&backup));
    for (p, h) in &snap.index {
        let src = data.join(p);
        println!(
            "{} -> {} | {} bytes {}",
            display(&src),
            display(&dst.join(p)),
            src.metadata()?.len(),
            h.as_deref().unwrap_or("directory")
        );
    }
    for p in current.keys().filter(|p| !snap.index.contains_key(*p)) {
        println!("Remove {}", display(&dst.join(p)))
    }
    if !apply {
        return Ok(());
    }
    let root = Root {
        path: dst.clone(),
        id: family.into(),
        pattern: String::new(),
        profiles: Profiles::new(),
        required: vec![],
        incomplete: false,
    };
    let undo = snapshot(cwd, &root)?;
    let swap = tempfile::tempdir_in(dst.parent().context("drive root")?)?;
    let staged = swap.path().join("new");
    mirror(&data, &staged, &snap.index, &backup)?;
    ensure!(tree(&dst)? == current, "destination changed");
    let old = swap.path().join("old");
    fs::rename(&dst, &old)?;
    if let Err(err) = fs::rename(&staged, &dst) {
        let kept = swap.keep();
        fs::rename(&old, &dst)
            .with_context(|| format!("rollback failed, previous files in {}", display(&kept)))?;
        return Err(err.into());
    }
    ensure!(
        tree(&dst)? == snap.index,
        "restore mismatch, backup {}",
        display(&undo)
    );
    Ok(())
}

#[test]
fn mismatch_reports_backup() -> Result<()> {
    let t = tempfile::tempdir()?;
    let p = t.path().join("slot");
    fs::write(&p, "before")?;
    let h = hash(&p)?;
    fs::write(&p, "after")?;
    let e = verify_copy(&p, &h, t.path()).unwrap_err().to_string();
    assert!(e.contains("mismatch") && e.contains(&display(t.path())));
    Ok(())
}
