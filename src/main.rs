use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use clap::Parser;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
};
use walkdir::WalkDir;

#[derive(Parser)]
enum Cli {
    Scan {
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    Verify {
        #[arg(long)]
        family: String,
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    Migrate {
        #[arg(long)]
        from: String,
        #[arg(long)]
        to: String,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        target_profile: Option<String>,
        #[arg(long, default_value = ".")]
        dir: PathBuf,
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        #[arg(long)]
        apply: bool,
    },
    Restore {
        #[arg(long)]
        backup: String,
        #[arg(long, conflicts_with = "apply")]
        dry_run: bool,
        #[arg(long)]
        apply: bool,
    },
}
#[derive(Deserialize)]
struct Registry {
    family: Vec<Family>,
}
#[derive(Deserialize)]
struct Family {
    id: String,
    display_name: String,
    discovery_paths: Vec<String>,
    profile_pattern: String,
    slot_globs: Vec<String>,
    notes: String,
    known_incompatibilities: Vec<String>,
}
fn component(s: &str) -> Result<()> {
    ensure!(
        !s.is_empty()
            && !s.ends_with(['.', ' '])
            && s.chars().all(|c| c.is_alphanumeric() || "._- ".contains(c))
            && !s.starts_with(' '),
        "unsafe component {s:?}"
    );
    let base = s.split('.').next().unwrap().trim().to_ascii_uppercase();
    ensure!(
        !matches!(base.as_str(), "CON" | "NUL" | "PRN" | "AUX")
            && !(base.len() == 4
                && (base.starts_with("COM") || base.starts_with("LPT"))
                && base.ends_with(|c: char| c.is_ascii_digit())),
        "reserved name {s}"
    );
    Ok(())
}
fn expand(s: &str, dir: &Path) -> Result<Option<PathBuf>> {
    let mut parts = s.split('%');
    let mut out = parts.next().unwrap().to_owned();
    while let Some(key) = parts.next() {
        let tail = parts.next().context("unpaired %")?;
        let Ok(value) = env::var(key) else {
            return Ok(None);
        };
        out += &value;
        out += tail;
    }
    let path = dir.join(out);
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(path.is_dir(), "expected directory {}", path.display());
    Ok(Some(dunce::canonicalize(path)?))
}
fn files(root: &Path) -> Result<Vec<PathBuf>> {
    let mut result = vec![];
    for e in WalkDir::new(root)
        .follow_root_links(false)
        .sort_by_file_name()
    {
        let e = e?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(
                fs::symlink_metadata(e.path())?.file_attributes() & 0x400 == 0,
                "reparse point {}",
                e.path().display()
            );
        }
        ensure!(
            e.file_type().is_dir() || e.file_type().is_file(),
            "link or special file {}",
            e.path().display()
        );
        if e.depth() > 0 {
            result.push(e.path().strip_prefix(root)?.to_owned())
        }
    }
    Ok(result)
}
type Profiles = BTreeMap<String, Vec<PathBuf>>;
struct Root {
    path: PathBuf,
    id: String,
    pattern: String,
    profiles: Profiles,
    required: Vec<glob::Pattern>,
}
impl Root {
    fn folder(&self, id: &str) -> Result<PathBuf> {
        component(id)?;
        Ok(self.path.join(self.pattern.replace("<account_id>", id)))
    }
    fn open(path: PathBuf, f: Option<&Family>) -> Result<Self> {
        let mut r = Self {
            path,
            id: f.map_or("custom", |x| &x.id).into(),
            pattern: f
                .map_or("<account_id>/saves", |x| &x.profile_pattern)
                .trim_end_matches('/')
                .into(),
            profiles: BTreeMap::new(),
            required: vec![],
        };
        component(&r.id)?;
        let parts: Vec<_> = r.pattern.split('/').collect();
        let pos = parts
            .iter()
            .position(|p| *p == "<account_id>")
            .context("missing <account_id>")?;
        for (i, p) in parts.iter().enumerate() {
            if i != pos {
                component(p)?
            }
        }
        let globs = f
            .map(|x| {
                x.slot_globs
                    .iter()
                    .map(|s| glob::Pattern::new(s))
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        r.required = globs.clone().unwrap_or_default();
        let entries = files(&r.path)?;
        for p in &entries {
            let Some(name) = p.iter().nth(pos).and_then(|x| x.to_str()) else {
                continue;
            };
            if p.iter().count() != parts.len() || !r.path.join(p).is_dir() {
                continue;
            }
            if r.folder(name)? == r.path.join(p) {
                let mut slots = vec![];
                for item in &entries {
                    if let Ok(rel) = item.strip_prefix(p)
                        && r.path.join(item).is_file()
                        && globs
                            .as_ref()
                            .is_none_or(|g| g.iter().any(|pat| pat.matches_path(rel)))
                    {
                        slots.push(rel.to_owned())
                    }
                }
                r.profiles.insert(name.into(), slots);
            }
        }
        if f.is_none() && r.profiles.is_empty() {
            r.pattern = "<account_id>".into();
            r.profiles.insert(
                "direct".into(),
                entries
                    .into_iter()
                    .filter(|p| r.path.join(p).is_file())
                    .collect(),
            );
            r.pattern.clear();
        }
        Ok(r)
    }
}
impl Registry {
    fn roots(&self, name: &str, dir: &Path) -> Result<Vec<Root>> {
        if let Some(f) = self.family.iter().find(|x| x.id == name) {
            let mut roots = vec![];
            for s in &f.discovery_paths {
                if let Some(p) = expand(s, dir)? {
                    println!(
                        "{} candidate {} | {} {}",
                        f.display_name,
                        p.display(),
                        f.notes,
                        f.known_incompatibilities.join(" ")
                    );
                    roots.push(Root::open(p, Some(f))?)
                }
            }
            Ok(roots)
        } else {
            let p = dunce::canonicalize(name)?;
            ensure!(p.is_dir(), "expected folder");
            Ok(vec![Root::open(p, None)?])
        }
    }
    fn one(&self, name: &str, dir: &Path) -> Result<Root> {
        let mut roots = self.roots(name, dir)?;
        ensure!(
            roots.len() == 1,
            "{name}: expected one existing root, found {}. Specify a path.",
            roots.len()
        );
        Ok(roots.pop().unwrap())
    }
}
fn hash(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
fn inspect(root: Root, verify: bool) -> Result<bool> {
    let mut valid = true;
    if root.profiles.is_empty() {
        println!("{} missing profiles", root.path.display());
        valid = false
    }
    for (id, slots) in &root.profiles {
        let mut bytes = 0;
        let mut latest = None;
        if verify {
            for g in &root.required {
                if !slots.iter().any(|p| g.matches_path(p)) {
                    println!("{id} missing {g}");
                    valid = false;
                }
            }
        }
        if slots.is_empty() {
            println!("{id} missing slots");
            valid = false
        }
        for rel in slots {
            let p = root.folder(id)?.join(rel);
            let m = p.metadata()?;
            bytes += m.len();
            latest = latest.max(Some(m.modified()?));
            if verify {
                let status = if m.len() == 0 {
                    valid = false;
                    "EMPTY (zero bytes)"
                } else {
                    "OK"
                };
                println!("{status} {} {}", hash(&p)?, p.display())
            }
        }
        println!(
            "{} profile={id} slots={} bytes={bytes} latest={}",
            root.path.display(),
            slots.len(),
            latest
                .map(|t| DateTime::<Utc>::from(t).to_rfc3339())
                .unwrap_or_default()
        );
    }
    Ok(valid)
}
mod transfer;
use transfer::*;
#[cfg(windows)]
mod ui;
fn main() -> Result<()> {
    #[cfg(windows)]
    if env::args_os().len() == 1 {
        return ui::run();
    }
    let cli = Cli::parse();
    let cwd = dunce::canonicalize(".")?;
    if let Cli::Restore { backup, apply, .. } = cli {
        return restore(&cwd, &backup, apply);
    }
    let config = match fs::read_to_string("families.toml") {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            include_str!("../families.toml").to_owned()
        }
        other => other?,
    };
    let reg: Registry = toml::from_str(&config)?;
    match cli {
        Cli::Scan { dir } => {
            let mut found = false;
            for f in &reg.family {
                for root in reg.roots(&f.id, &dir)? {
                    found = true;
                    inspect(root, false)?;
                }
            }
            if !found {
                println!("No candidate roots found")
            }
        }
        Cli::Verify { family, dir } => {
            ensure!(
                inspect(reg.one(&family, &dir)?, true)?,
                "verification failed"
            )
        }
        Cli::Migrate {
            from,
            to,
            profile,
            target_profile,
            apply,
            dir,
            ..
        } => migrate(
            &cwd,
            reg.one(&from, &dir)?,
            reg.one(&to, &dir)?,
            profile.as_deref(),
            target_profile.as_deref(),
            apply,
        )?,
        _ => unreachable!(),
    }
    Ok(())
}
#[cfg(test)]
mod tests;
