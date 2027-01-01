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
mod paths;
use paths::*;

#[derive(Parser)]
struct Options {
    #[arg(
        long,
        global = true,
        help = "Print absolute paths instead of redacted labels"
    )]
    show_paths: bool,
    #[command(subcommand)]
    command: Cli,
}
#[derive(clap::Subcommand)]
enum Cli {
    Scan {
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    Verify {
        #[arg(long)]
        family: Option<String>,
        #[arg(long)]
        dir: Option<PathBuf>,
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
    validate(Path::new(&out))?;
    let Some(path) = checked(&dir.join(out))? else {
        return Ok(None);
    };
    ensure!(path.is_dir(), "expected a directory");
    Ok(Some(path))
}
fn files(root: &Path) -> Result<Vec<PathBuf>> {
    Ok(entries(&existing(root)?, false)?.0)
}
type Profiles = BTreeMap<String, Vec<PathBuf>>;
struct Root {
    path: PathBuf,
    id: String,
    pattern: String,
    profiles: Profiles,
    required: Vec<glob::Pattern>,
    oversized: bool,
}
impl Root {
    fn folder(&self, id: &str) -> Result<PathBuf> {
        component(id)?;
        Ok(self.path.join(self.pattern.replace("<account_id>", id)))
    }
    fn open(path: PathBuf, f: Option<&Family>) -> Result<Self> {
        let path = existing(&path)?;
        let mut r = Self {
            path,
            id: f.map_or("custom", |x| &x.id).into(),
            pattern: f
                .map_or("<account_id>/saves", |x| &x.profile_pattern)
                .trim_end_matches('/')
                .into(),
            profiles: BTreeMap::new(),
            required: vec![],
            oversized: false,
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
        let (entries, oversized) = entries(&r.path, true)?;
        r.oversized = oversized;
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
                        display(&p),
                        f.notes,
                        f.known_incompatibilities.join(" ")
                    );
                    roots.push(Root::open(p, Some(f))?)
                }
            }
            Ok(roots)
        } else {
            let p = existing(Path::new(name))?;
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
    digest(path, false)
}
fn slot_hash(path: &Path) -> Result<String> {
    digest(path, true)
}
fn digest(path: &Path, bounded: bool) -> Result<String> {
    use std::io::Read;
    let file = fs::File::open(existing(path)?)?;
    let size = file.metadata()?.len();
    ensure!(!bounded || size <= LIMIT, "slot exceeds 64 MiB");
    let mut h = Sha256::new();
    ensure!(
        io::copy(&mut file.take(size), &mut h)? == size && path.metadata()?.len() == size,
        "file changed during hashing"
    );
    Ok(format!("{:x}", h.finalize()))
}
fn inspect(root: Root, verify: bool) -> Result<bool> {
    let mut valid = !root.oversized;
    if root.profiles.is_empty() {
        println!("{} missing profiles", display(&root.path));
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
            let m = existing(&p)?.metadata()?;
            ensure!(m.len() <= LIMIT, "slot exceeds 64 MiB");
            bytes += m.len();
            latest = latest.max(Some(m.modified()?));
            if verify {
                let status = if m.len() == 0 {
                    valid = false;
                    "EMPTY (zero bytes)"
                } else {
                    "OK"
                };
                println!("{status} {} {}", slot_hash(&p)?, display(&p))
            }
        }
        println!(
            "{} profile={id} slots={} bytes={bytes} latest={}",
            display(&root.path),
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
    let options = Options::parse();
    SHOW.store(options.show_paths, std::sync::atomic::Ordering::Relaxed);
    let cli = options.command;
    let cwd = dunce::canonicalize(".")?;
    if let Cli::Restore { backup, apply, .. } = cli {
        return restore(&cwd, &backup, apply);
    }
    let registry_path = Path::new("families.toml");
    if fs::symlink_metadata(registry_path).is_ok() {
        existing(registry_path)?;
    }
    let config = match fs::read_to_string(registry_path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            include_str!("../families.toml").to_owned()
        }
        other => other?,
    };
    let reg: Registry = toml::from_str(&config)?;
    match cli {
        Cli::Scan { dir } => {
            let mut found = false;
            validate(&dir)?;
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
                inspect(
                    match family {
                        Some(id) => {
                            ensure!(
                                reg.family.iter().any(|f| f.id == id),
                                "unknown family, use --dir for a save folder"
                            );
                            let dir = dir.unwrap_or_else(|| PathBuf::from("."));
                            validate(&dir)?;
                            reg.one(&id, &dir)?
                        }
                        None => Root::open(dir.context("supply --family or --dir")?, None)?,
                    },
                    true
                )?,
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
