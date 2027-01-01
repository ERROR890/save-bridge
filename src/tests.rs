use super::*;
fn fixture() -> Result<tempfile::TempDir> {
    let t = tempfile::tempdir()?;
    for (name, data) in [("src/A/saves", "new"), ("dst/B/saves", "old")] {
        let p = t.path().join(name);
        fs::create_dir_all(&p)?;
        fs::write(p.join("slot.sav"), data)?;
    }
    fs::write(t.path().join("dst/settings"), "keep")?;
    fs::write(t.path().join("src/A/saves/extra"), "extra")?;
    Ok(t)
}
fn run(p: &Path, apply: bool) -> Result<()> {
    migrate(
        p,
        Root::open(p.join("src"), None)?,
        Root::open(p.join("dst"), None)?,
        Some("A"),
        Some("B"),
        apply,
    )
}
fn backup(p: &Path) -> Result<PathBuf> {
    Ok(fs::read_dir(p.join("backups/custom"))?
        .next()
        .unwrap()?
        .path())
}
#[test]
fn preview() -> Result<()> {
    let t = fixture()?;
    let p = t.path();
    let before = tree(p)?;
    run(p, false)?;
    assert_eq!(tree(p)?, before);
    Ok(())
}
#[test]
fn apply_and_remap() -> Result<()> {
    let t = fixture()?;
    let p = t.path();
    let old = tree(&p.join("dst"))?;
    let src = tree(&p.join("src"))?;
    run(p, true)?;
    assert_eq!(tree(&backup(p)?.join("data"))?, old);
    assert_eq!(tree(&p.join("src"))?, src);
    assert_eq!(fs::read(p.join("dst/B/saves/slot.sav"))?, b"new");
    assert!(!p.join("dst/A").exists());
    Ok(())
}
#[test]
fn round_trip() -> Result<()> {
    let t = fixture()?;
    let p = t.path();
    let old = tree(&p.join("dst"))?;
    run(p, true)?;
    let id = format!(
        "custom/{}",
        backup(p)?.file_name().unwrap().to_string_lossy()
    );
    let before = tree(p)?;
    restore(p, &id, false)?;
    assert_eq!(tree(p)?, before);
    restore(p, &id, true)?;
    assert_eq!(tree(&p.join("dst"))?, old);
    Ok(())
}
#[test]
fn corrupt_backup() -> Result<()> {
    let t = fixture()?;
    let p = t.path();
    run(p, true)?;
    let b = backup(p)?;
    fs::write(b.join("data/settings"), "broken")?;
    let before = tree(p)?;
    let id = format!("custom/{}", b.file_name().unwrap().to_string_lossy());
    assert!(restore(p, &id, true).is_err());
    assert_eq!(before, tree(p)?);
    Ok(())
}
#[test]
fn overlap() -> Result<()> {
    let t = fixture()?;
    let p = t.path();
    assert!(
        migrate(
            p,
            Root::open(p.join("src"), None)?,
            Root::open(p.join("src/A"), None)?,
            None,
            None,
            true
        )
        .is_err()
    );
    Ok(())
}
#[test]
fn registry() -> Result<()> {
    let r: Registry = toml::from_str(include_str!("../families.toml"))?;
    let t = fixture()?;
    for f in r.family {
        let profiles = Root::open(t.path().join("src"), Some(&f))?.profiles;
        assert_eq!(profiles["A"].len(), 2)
    }
    Ok(())
}

#[test]
fn bounded_discovery() -> Result<()> {
    let t = fixture()?;
    let root = t.path().join("src");
    let dir = root.join("A/saves");
    let real = dir.join("user/container/slot/v1");
    fs::create_dir_all(&real)?;
    fs::write(real.join("0"), "data")?;
    assert!(!Root::open(root.clone(), None)?.incomplete);
    fs::create_dir(real.join("deep"))?;
    fs::write(real.join("deep/hidden"), "hidden")?;
    let r = Root::open(root.clone(), None)?;
    assert!(r.incomplete);
    let dst = Root::open(t.path().join("dst"), None)?;
    assert!(migrate(t.path(), r, dst, Some("A"), Some("B"), true).is_err());
    fs::File::create(dir.join("large"))?.set_len(LIMIT + 1)?;
    fs::File::create(dir.join("exact"))?.set_len(LIMIT)?;
    let slots = Root::open(root, None)?.profiles.remove("A").unwrap();
    assert_eq!(
        slots,
        ["exact", "extra", "slot.sav", "user/container/slot/v1/0"].map(PathBuf::from)
    );
    assert!(slot_hash(&dir.join("large")).is_err());
    Ok(())
}
#[test]
fn reject_escapes() -> Result<()> {
    let t = fixture()?;
    let p = t.path();
    assert!(expand("../outside", p).is_err());
    assert!(within(p, Path::new("src/../../outside")).is_err());
    assert!(restore(p, "../20270101-000000", true).is_err());
    run(p, true)?;
    let b = backup(p)?;
    let id = format!("custom/{}", b.file_name().unwrap().to_string_lossy());
    let manifest = b.join("snapshot.json");
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&manifest)?)?;
    json["destination"] = "src/../dst".into();
    fs::write(manifest, serde_json::to_vec(&json)?)?;
    let before = tree(p)?;
    assert!(restore(p, &id, true).is_err());
    assert_eq!(tree(p)?, before);
    Ok(())
}
#[test]
fn links_are_not_walked() -> Result<()> {
    let t = fixture()?;
    let p = t.path();
    let link = p.join("src/A/linked");
    #[cfg(windows)]
    let output=std::process::Command::new("powershell.exe").args(["-NoProfile","-Command","New-Item -ItemType Junction -Path $env:TEST_LINK -Target $env:TEST_DEST -ErrorAction Stop"]).env("TEST_LINK",&link).env("TEST_DEST",p.join("dst")).output()?;
    #[cfg(windows)]
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(p.join("dst"), &link)?;
    assert!(checked(&link.join("settings"))?.is_none());
    assert!(
        !entries(&p.join("src"), true)?
            .0
            .iter()
            .any(|v| v.starts_with("A/linked"))
    );
    assert!(tree(&p.join("src")).is_err());
    assert!(within(p, Path::new("src/A/linked/new")).is_err());
    Ok(())
}
