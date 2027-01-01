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
        p.display(),
        backup.display()
    );
    Ok(())
}
fn copy(src: &Path, dst: &Path, digest: &str, backup: &Path) -> Result<()> {
    let parent = dst.parent().context("missing parent")?;
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    io::copy(&mut fs::File::open(src)?, &mut tmp)?;
    tmp.as_file().sync_all()?;
    verify_copy(tmp.path(), digest, backup)?;
    tmp.persist(dst)?;
    verify_copy(dst, digest, backup)?;
    verify_copy(src, digest, backup)
}
fn mirror(src: &Path, dst: &Path, index: &Tree, backup: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for (rel, digest) in index {
        let p = dst.join(rel);
        match digest {
            Some(h) => copy(&src.join(rel), &p, h, backup)?,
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
        a.display(),
        b.display()
    );
    Ok(())
}
fn safe_directory(path: &Path) -> Result<()> {
    if path.try_exists()? {
        ensure!(
            fs::symlink_metadata(path)?.is_dir() && dunce::canonicalize(path)? == path,
            "unsafe directory {}",
            path.display()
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
    let index = tree(&dst.path)?;
    mirror(&dst.path, &backup.join("data"), &index, &backup)?;
    ensure!(
        tree(&dst.path)? == index,
        "destination changed during backup"
    );
    let destination = pathdiff::diff_paths(&dst.path, cwd).context("cannot resolve destination")?;
    let manifest = backup.join("snapshot.json");
    let bytes = serde_json::to_vec(&Snapshot {
        destination,
        index,
        location: location(&dst.path),
    })?;
    fs::write(&manifest, &bytes)?;
    ensure!(fs::read(manifest)? == bytes, "manifest mismatch");
    println!(
        "Backup {}\nsave-bridge restore --backup {}/{} --apply",
        backup.display(),
        dst.id,
        stamp
    );
    Ok(backup)
}
pub(super) fn migrate(
    cwd: &Path,
    src: Root,
    dst: Root,
    profile: Option<&str>,
    target: Option<&str>,
    apply: bool,
) -> Result<()> {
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
    let mut plan = vec![];
    for rel in slots {
        let a = src.folder(id)?.join(rel);
        let b = folder.join(rel);
        let h = hash(&a)?;
        println!(
            "profile={id} -> {} | {} -> {} | {} bytes SHA-256 {h}",
            if dst.pattern.is_empty() { "direct" } else { to },
            a.display(),
            b.display(),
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
        copy(&a, &b, &h, &backup).with_context(|| {
            format!(
                "copy failed for {}, backup {}",
                b.display(),
                backup.display()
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
    files(&backup)?;
    let snap: Snapshot = serde_json::from_slice(&fs::read(backup.join("snapshot.json"))?)?;
    let data = backup.join("data");
    ensure!(tree(&data)? == snap.index, "backup damaged");
    let raw = cwd.join(snap.destination);
    ensure!(
        fs::symlink_metadata(&raw)?.is_dir(),
        "destination missing or linked"
    );
    let dst = dunce::canonicalize(&raw)?;
    ensure!(
        location(&dst) == snap.location,
        "destination moved or redirected"
    );
    separate(&base, &dst)?;
    let current = tree(&dst)?;
    println!("Replace {} from {}", dst.display(), backup.display());
    for (p, h) in &snap.index {
        let src = data.join(p);
        println!(
            "{} -> {} | {} bytes {}",
            src.display(),
            dst.join(p).display(),
            src.metadata()?.len(),
            h.as_deref().unwrap_or("directory")
        );
    }
    for p in current.keys().filter(|p| !snap.index.contains_key(*p)) {
        println!("Remove {}", dst.join(p).display())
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
            .with_context(|| format!("rollback failed, previous files in {}", kept.display()))?;
        return Err(err.into());
    }
    ensure!(
        tree(&dst)? == snap.index,
        "restore mismatch, backup {}",
        undo.display()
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
    assert!(e.contains("mismatch") && e.contains(t.path().to_str().unwrap()));
    Ok(())
}
