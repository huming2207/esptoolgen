//! Access to a build package that is either a directory or a .zip archive.
//! `flasher_args.json` may sit at the root or in a subdirectory (e.g. `build/`);
//! image paths in it are resolved relative to wherever it was found.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

const ARGS_FILE: &str = "flasher_args.json";
const MAX_DEPTH: usize = 4;

pub enum Package {
    Dir(PathBuf),
    Zip {
        /// Directory prefix inside the archive ("" or "foo/build/").
        root: String,
        files: HashMap<String, Vec<u8>>,
    },
}

impl Package {
    pub fn open(input: &Path) -> Result<Self> {
        let meta = std::fs::metadata(input)
            .with_context(|| format!("cannot access {}", input.display()))?;
        if meta.is_dir() {
            let root = find_in_dir(input, 0)?.with_context(|| {
                format!(
                    "no {ARGS_FILE} found in {} (searched {MAX_DEPTH} levels deep)",
                    input.display()
                )
            })?;
            Ok(Package::Dir(root))
        } else {
            open_zip(input)
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Package::Dir(root) => format!("directory, using {}", root.join(ARGS_FILE).display()),
            Package::Zip { root, .. } => format!("zip archive, using {root}{ARGS_FILE}"),
        }
    }

    pub fn read(&self, rel: &str) -> Result<Vec<u8>> {
        let rel = normalize(rel)?;
        match self {
            Package::Dir(root) => {
                let p = root.join(&rel);
                std::fs::read(&p).with_context(|| format!("cannot read {}", p.display()))
            }
            Package::Zip { root, files } => {
                let key = format!("{root}{rel}");
                files
                    .get(&key)
                    .cloned()
                    .with_context(|| format!("{key} not found in archive"))
            }
        }
    }
}

/// Reject absolute paths and `..` so a package can only reference files inside itself.
fn normalize(rel: &str) -> Result<String> {
    let rel = rel.replace('\\', "/");
    let mut parts = Vec::new();
    for c in Path::new(&rel).components() {
        match c {
            Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => bail!("path {rel:?} in {ARGS_FILE} escapes the package"),
        }
    }
    if parts.is_empty() {
        bail!("empty path in {ARGS_FILE}");
    }
    Ok(parts.join("/"))
}

/// Breadth-first: prefer the shallowest flasher_args.json.
fn find_in_dir(dir: &Path, depth: usize) -> Result<Option<PathBuf>> {
    if dir.join(ARGS_FILE).is_file() {
        return Ok(Some(dir.to_path_buf()));
    }
    if depth >= MAX_DEPTH {
        return Ok(None);
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .collect();
    subdirs.sort();
    let mut found = Vec::new();
    for d in subdirs {
        if let Some(p) = find_in_dir(&d, depth + 1)? {
            found.push(p);
        }
    }
    found.sort_by_key(|p| p.components().count());
    Ok(found.into_iter().next())
}

fn open_zip(path: &Path) -> Result<Package> {
    let f = File::open(path)?;
    let mut zip = zip::ZipArchive::new(f).with_context(|| {
        format!(
            "{} is neither a directory nor a zip archive",
            path.display()
        )
    })?;
    let mut files = HashMap::new();
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if !entry.is_file() {
            continue;
        }
        let name = entry
            .name()
            .context("bad file name in zip")?
            .replace('\\', "/");
        let mut buf = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut buf)
            .with_context(|| format!("extracting {name}"))?;
        files.insert(name, buf);
    }
    let root = files
        .keys()
        .filter(|k| *k == ARGS_FILE || k.ends_with(&format!("/{ARGS_FILE}")))
        .min_by_key(|k| k.matches('/').count())
        .map(|k| k[..k.len() - ARGS_FILE.len()].to_owned())
        .with_context(|| format!("no {ARGS_FILE} in {}", path.display()))?;
    Ok(Package::Zip { root, files })
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn normalize_paths() {
        assert_eq!(normalize("./a/b.bin").unwrap(), "a/b.bin");
        assert_eq!(normalize("a\\b.bin").unwrap(), "a/b.bin");
        assert!(normalize("../x.bin").is_err());
        assert!(normalize("/etc/passwd").is_err());
    }
}
