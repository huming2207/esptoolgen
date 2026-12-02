//! Third-party browser libraries: referenced from a CDN, or downloaded (and cached)
//! at generation time and inlined into the page.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde_json::{Value, json};

pub const ESPTOOL_URL: &str = "https://cdn.jsdelivr.net/npm/esptool-js@0.7.1/bundle.js";
pub const XTERM_URL: &str = "https://cdn.jsdelivr.net/npm/@xterm/xterm@6.0.0/lib/xterm.mjs";
pub const XTERM_FIT_URL: &str =
    "https://cdn.jsdelivr.net/npm/@xterm/addon-fit@0.11.0/lib/addon-fit.mjs";
pub const XTERM_CSS_URL: &str = "https://cdn.jsdelivr.net/npm/@xterm/xterm@6.0.0/css/xterm.css";

#[derive(Clone, Copy, PartialEq)]
pub enum AssetMode {
    Cdn,
    Bundle,
}

pub enum Asset {
    Url(String),
    Inline(String),
}

pub struct Libs {
    esptool: Asset,
    xterm: Asset,
    fit: Asset,
    css: Asset,
}

impl Libs {
    pub fn resolve(
        mode: AssetMode,
        use_cache: bool,
        esptool: &str,
        xterm: &str,
        fit: &str,
        css: &str,
    ) -> Result<Self> {
        let get = |spec: &str| resolve_one(spec, mode, use_cache);
        Ok(Libs {
            esptool: get(esptool)?,
            xterm: get(xterm)?,
            fit: get(fit)?,
            css: get(css)?,
        })
    }

    /// JS module descriptors consumed by the page's loader: `{url}` or `{b64}`.
    pub fn js_json(&self) -> Value {
        let one = |a: &Asset| match a {
            Asset::Url(u) => json!({ "url": u }),
            Asset::Inline(src) => {
                json!({ "b64": base64::engine::general_purpose::STANDARD.encode(strip_source_map(src)) })
            }
        };
        json!({ "esptool": one(&self.esptool), "xterm": one(&self.xterm), "fit": one(&self.fit) })
    }

    pub fn css_tag(&self) -> String {
        match &self.css {
            Asset::Url(u) => format!(
                r#"<link rel="stylesheet" href="{}">"#,
                u.replace('"', "%22")
            ),
            Asset::Inline(css) => format!(
                "<style>\n{}\n</style>",
                strip_source_map(css).replace("</style", "<\\/style")
            ),
        }
    }
}

fn is_url(spec: &str) -> bool {
    spec.starts_with("https://") || spec.starts_with("http://")
}

fn resolve_one(spec: &str, mode: AssetMode, use_cache: bool) -> Result<Asset> {
    if !is_url(spec) {
        // A local file is always inlined: the page can't reference it reliably.
        let text = std::fs::read_to_string(spec).with_context(|| format!("reading {spec}"))?;
        return Ok(Asset::Inline(text));
    }
    match mode {
        AssetMode::Cdn => Ok(Asset::Url(spec.to_owned())),
        AssetMode::Bundle => Ok(Asset::Inline(fetch(spec, use_cache)?)),
    }
}

fn cache_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".cache")))
        .map(|d| d.join("esptoolgen"))
}

fn cache_key(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "-_.@".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn fetch(url: &str, use_cache: bool) -> Result<String> {
    let cached = if use_cache {
        cache_dir().map(|d| d.join(cache_key(url)))
    } else {
        None
    };
    if let Some(p) = &cached
        && let Ok(s) = std::fs::read_to_string(p)
    {
        eprintln!("Library:   {url} (cached)");
        return Ok(s);
    }
    eprintln!("Library:   downloading {url}");
    let mut resp = ureq::get(url).call().with_context(|| {
        format!("downloading {url} (use --esptool-js etc. with local files to work offline)")
    })?;
    let body = resp
        .body_mut()
        .with_config()
        .limit(16 * 1024 * 1024)
        .read_to_string()
        .with_context(|| format!("reading {url}"))?;
    if body.trim().is_empty() {
        bail!("{url} returned an empty body");
    }
    if let Some(p) = &cached {
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(p, &body);
    }
    Ok(body)
}

/// Inlined code has no map file next to it; drop the reference so DevTools doesn't complain.
fn strip_source_map(src: &str) -> String {
    src.lines()
        .filter(|l| {
            let t = l.trim_start();
            !(t.starts_with("//# sourceMappingURL=") || t.starts_with("/*# sourceMappingURL="))
        })
        .collect::<Vec<_>>()
        .join("\n")
}
