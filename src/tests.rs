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
        assert_eq!(
            Root::open(t.path().join("src"), Some(&f))?.profiles["A"].len(),
            2
        )
    }
    Ok(())
}
