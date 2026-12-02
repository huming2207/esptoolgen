//! esptoolgen — turn an ESP-IDF CI build package (anything with a `flasher_args.json`)
//! into a single self-contained HTML page that flashes the device over WebSerial
//! using esptool-js, with an xterm.js serial monitor.

mod assets;
mod package;

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use clap::Parser;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::assets::{AssetMode, Libs};
use crate::package::Package;

const TEMPLATE: &str = include_str!("template.html");

#[derive(Parser, Debug)]
#[command(
    version,
    about = "Generate a single-file WebSerial flasher page from an ESP-IDF build package",
    long_about = "Reads <INPUT>/flasher_args.json (a directory or a .zip CI artifact; \
                  the file may be nested), embeds every image from `flash_files` as base64 \
                  together with its SHA-256, and writes one HTML page that can connect, \
                  flash, erase and monitor an ESP chip from Chrome/Edge via WebSerial."
)]
struct Cli {
    /// Build package: a directory or a .zip containing flasher_args.json
    input: PathBuf,

    /// Output HTML file [default: <package-name>.html in the current directory]
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Page title [default: "<project> <version>" from the app image, or the package name]
    #[arg(short, long)]
    title: Option<String>,

    /// Inline esptool-js, xterm.js and its CSS into the page so it works fully offline
    #[arg(short, long)]
    bundle: bool,

    /// Default flashing baud rate shown on the page
    #[arg(long, default_value_t = 921_600)]
    baud: u32,

    /// Default serial monitor baud rate shown on the page
    #[arg(long, default_value_t = 115_200)]
    monitor_baud: u32,

    /// Override the target chip (e.g. esp32s3) instead of reading it from flasher_args.json
    #[arg(long)]
    chip: Option<String>,

    /// esptool-js ES module: URL, or local file path (local files are always inlined)
    #[arg(long, default_value = assets::ESPTOOL_URL)]
    esptool_js: String,

    /// xterm.js ES module: URL or local file path
    #[arg(long, default_value = assets::XTERM_URL)]
    xterm_js: String,

    /// xterm.js stylesheet: URL or local file path
    #[arg(long, default_value = assets::XTERM_CSS_URL)]
    xterm_css: String,

    /// xterm.js fit addon ES module: URL or local file path
    #[arg(long, default_value = assets::XTERM_FIT_URL)]
    xterm_fit_js: String,

    /// Do not use or populate the download cache when bundling
    #[arg(long)]
    no_cache: bool,

    /// Embed images as plain base64 instead of gzip + base64. By default the images
    /// are gzipped and the page unpacks them with the browser's DecompressionStream
    #[arg(long)]
    no_compress: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    title: String,
    package_name: String,
    generated_at: u64,
    generator: String,
    chip: Option<String>,
    flash_mode: String,
    flash_freq: String,
    flash_size: String,
    before: String,
    after: String,
    default_baud: u32,
    monitor_baud: u32,
    app: Option<AppInfo>,
    images: Vec<Image>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    project: String,
    version: String,
    idf_version: String,
    build_date: String,
    build_time: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Image {
    role: Option<String>,
    path: String,
    offset: u32,
    size: usize,
    sha256: String,
    encrypted: bool,
    /// How `data` is packed before base64: absent = raw bytes, "gzip" = gzipped.
    /// `size` and `sha256` always describe the unpacked image.
    #[serde(skip_serializing_if = "Option::is_none")]
    encoding: Option<&'static str>,
    data: String,
    /// Bytes stored in the page before base64 (for the log only).
    #[serde(skip)]
    packed_size: usize,
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    let pkg = Package::open(&cli.input)?;
    eprintln!("Package:   {} ({})", cli.input.display(), pkg.describe());

    let args: Value = serde_json::from_slice(&pkg.read("flasher_args.json")?)
        .context("flasher_args.json is not valid JSON")?;

    // ---- flash settings -------------------------------------------------------------
    let settings = args.get("flash_settings");
    let setting = |key: &str, flag: &str| -> String {
        settings
            .and_then(|s| s.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| write_flash_arg(&args, flag))
            .unwrap_or_else(|| "keep".to_owned())
    };
    let flash_mode = setting("flash_mode", "--flash-mode");
    let flash_freq = setting("flash_freq", "--flash-freq");
    let flash_size = setting("flash_size", "--flash-size");

    let extra = args.get("extra_esptool_args");
    let extra_str = |k: &str| extra.and_then(|e| e.get(k)).and_then(Value::as_str);
    let chip = cli
        .chip
        .clone()
        .or_else(|| extra_str("chip").map(str::to_owned));
    // esptool.py spells these with dashes, esptool-js with underscores.
    let before = extra_str("before")
        .unwrap_or("default_reset")
        .replace('-', "_");
    let after = extra_str("after").unwrap_or("hard_reset").replace('-', "_");

    // ---- images ----------------------------------------------------------------------
    // Role names (bootloader, app, otadata, ...) come from the top-level objects that
    // carry an "offset" and a "file".
    let mut roles: BTreeMap<u32, (String, bool)> = BTreeMap::new();
    if let Some(obj) = args.as_object() {
        for (name, v) in obj {
            if let (Some(off), Some(_)) = (v.get("offset").and_then(Value::as_str), v.get("file")) {
                let encrypted = matches!(v.get("encrypted"), Some(Value::String(s)) if s == "true")
                    || matches!(v.get("encrypted"), Some(Value::Bool(true)));
                if let Ok(off) = parse_offset(off) {
                    roles.insert(off, (name.clone(), encrypted));
                }
            }
        }
    }

    let flash_files = args
        .get("flash_files")
        .and_then(Value::as_object)
        .context("flasher_args.json has no \"flash_files\" object")?;
    if flash_files.is_empty() {
        bail!("\"flash_files\" in flasher_args.json is empty");
    }

    let b64 = base64::engine::general_purpose::STANDARD;
    let mut images = Vec::new();
    let mut app_info = None;
    for (off_str, file) in flash_files {
        let offset = parse_offset(off_str)
            .with_context(|| format!("bad flash offset {off_str:?} in flash_files"))?;
        let path = file
            .as_str()
            .with_context(|| format!("flash_files[{off_str}] is not a string"))?;
        let data = pkg
            .read(path)
            .with_context(|| format!("reading image for offset {off_str}"))?;
        if data.is_empty() {
            bail!("{path} is empty");
        }
        let sha256 = hex(&Sha256::digest(&data));
        let (role, encrypted) = roles
            .get(&offset)
            .cloned()
            .map(|(r, e)| (Some(r), e))
            .unwrap_or((None, false));
        if encrypted {
            eprintln!(
                "warning:   {path} is marked encrypted; esptool-js cannot encrypt on the fly, \
                 it will be written as-is"
            );
        }
        if app_info.is_none() && (role.as_deref() == Some("app") || role.is_none()) {
            app_info = parse_app_desc(&data);
        }
        let (encoding, packed) = if cli.no_compress {
            (None, data.clone())
        } else {
            let gz = gzip(&data).with_context(|| format!("compressing {path}"))?;
            (Some("gzip"), gz)
        };
        images.push(Image {
            role,
            path: path.to_owned(),
            offset,
            size: data.len(),
            sha256,
            encrypted,
            encoding,
            data: b64.encode(&packed),
            packed_size: packed.len(),
        });
    }
    images.sort_by_key(|i| i.offset);
    check_overlaps(&images)?;
    for i in &images {
        let packed = match i.encoding {
            Some(enc) => format!("  ({enc} {} B)", i.packed_size),
            None => String::new(),
        };
        eprintln!(
            "  0x{:08x}  {:>9} B{packed}  sha256 {}…  {}{}",
            i.offset,
            i.size,
            &i.sha256[..16],
            i.path,
            i.role
                .as_deref()
                .map(|r| format!("  [{r}]"))
                .unwrap_or_default()
        );
    }

    // ---- metadata --------------------------------------------------------------------
    let package_name = package_name(&cli.input);
    let title = cli.title.clone().unwrap_or_else(|| match &app_info {
        Some(a) if !a.project.is_empty() => {
            format!("{} {}", a.project, a.version).trim().to_owned()
        }
        _ => package_name.clone(),
    });
    if let Some(a) = &app_info {
        eprintln!(
            "App:       {} {} (ESP-IDF {}, built {} {})",
            a.project, a.version, a.idf_version, a.build_date, a.build_time
        );
    }
    eprintln!(
        "Target:    {}  mode={flash_mode} freq={flash_freq} size={flash_size}",
        chip.as_deref().unwrap_or("(any)")
    );

    let manifest = Manifest {
        title: title.clone(),
        package_name: package_name.clone(),
        generated_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        generator: format!("esptoolgen {}", env!("CARGO_PKG_VERSION")),
        chip,
        flash_mode,
        flash_freq,
        flash_size,
        before,
        after,
        default_baud: cli.baud,
        monitor_baud: cli.monitor_baud,
        app: app_info,
        images,
    };

    // ---- libraries -------------------------------------------------------------------
    let mode = if cli.bundle {
        AssetMode::Bundle
    } else {
        AssetMode::Cdn
    };
    let libs = Libs::resolve(
        mode,
        !cli.no_cache,
        &cli.esptool_js,
        &cli.xterm_js,
        &cli.xterm_fit_js,
        &cli.xterm_css,
    )?;

    // ---- render ----------------------------------------------------------------------
    let html = TEMPLATE
        .replace("{{TITLE}}", &html_escape(&title))
        .replace("<!--{{XTERM_CSS}}-->", &libs.css_tag())
        .replace("{{LIBS_JSON}}", &script_json(&libs.js_json())?)
        .replace("{{MANIFEST_JSON}}", &script_json(&manifest)?);

    let output = cli
        .output
        .clone()
        .unwrap_or_else(|| PathBuf::from(format!("{}.html", sanitize_file_name(&package_name))));
    std::fs::write(&output, &html).with_context(|| format!("writing {}", output.display()))?;
    eprintln!(
        "Wrote      {} ({:.1} KiB, libraries {})",
        output.display(),
        html.len() as f64 / 1024.0,
        if cli.bundle { "inlined" } else { "from CDN" }
    );
    Ok(())
}

/// Gzip at maximum compression. The header has mtime 0, so output is reproducible.
fn gzip(data: &[u8]) -> Result<Vec<u8>> {
    let mut enc = GzEncoder::new(Vec::with_capacity(data.len() / 2), Compression::best());
    enc.write_all(data)?;
    Ok(enc.finish()?)
}

/// Look up `--flag value` in `write_flash_args`.
fn write_flash_arg(args: &Value, flag: &str) -> Option<String> {
    let list = args.get("write_flash_args")?.as_array()?;
    let pos = list.iter().position(|v| v.as_str() == Some(flag))?;
    list.get(pos + 1)?.as_str().map(str::to_owned)
}

fn parse_offset(s: &str) -> Result<u32> {
    let s = s.trim();
    let v = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(h, 16)?
    } else {
        s.parse()?
    };
    Ok(v)
}

fn check_overlaps(images: &[Image]) -> Result<()> {
    for w in images.windows(2) {
        let end = w[0].offset as u64 + w[0].size as u64;
        if end > w[1].offset as u64 {
            bail!(
                "{} (0x{:x}..0x{:x}) overlaps {} at 0x{:x}",
                w[0].path,
                w[0].offset,
                end,
                w[1].path,
                w[1].offset
            );
        }
    }
    Ok(())
}

/// Parse `esp_app_desc_t`, which ESP-IDF places right after the image header and the
/// first segment header (offset 32) of an application image.
fn parse_app_desc(data: &[u8]) -> Option<AppInfo> {
    const BASE: usize = 32;
    if data.len() < BASE + 144 || data[0] != 0xE9 {
        return None;
    }
    let magic = u32::from_le_bytes(data[BASE..BASE + 4].try_into().ok()?);
    if magic != 0xABCD_5432 {
        return None;
    }
    let cstr = |from: usize, len: usize| -> String {
        let s = &data[BASE + from..BASE + from + len];
        let end = s.iter().position(|&b| b == 0).unwrap_or(len);
        String::from_utf8_lossy(&s[..end]).trim().to_owned()
    };
    Some(AppInfo {
        version: cstr(16, 32),
        project: cstr(48, 32),
        build_time: cstr(80, 16),
        build_date: cstr(96, 16),
        idf_version: cstr(112, 32),
    })
}

fn package_name(input: &Path) -> String {
    let p = input.canonicalize().unwrap_or_else(|_| input.to_path_buf());
    let name = if p.is_file() {
        p.file_stem()
    } else {
        p.file_name()
    };
    name.map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "firmware".to_owned())
}

fn sanitize_file_name(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// JSON that is safe to place inside a `<script type="application/json">` element.
/// `<` only ever appears inside JSON strings, where `<` is an equivalent escape.
fn script_json<T: Serialize>(v: &T) -> Result<String> {
    Ok(serde_json::to_string(v)?.replace('<', "\\u003c"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets() {
        assert_eq!(parse_offset("0x8000").unwrap(), 0x8000);
        assert_eq!(parse_offset("65536").unwrap(), 0x10000);
        assert!(parse_offset("zz").is_err());
    }

    #[test]
    fn gzip_round_trip() {
        use std::io::Read as _;
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let gz = gzip(&data).unwrap();
        assert!(gz.len() < data.len());
        assert_eq!(&gz[..2], &[0x1f, 0x8b]); // gzip magic, what DecompressionStream("gzip") expects
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(&gz[..])
            .read_to_end(&mut out)
            .unwrap();
        assert_eq!(out, data);
        assert_eq!(gzip(&data).unwrap(), gz, "output must be reproducible");
    }

    #[test]
    fn script_json_escapes_closing_tags() {
        let s = script_json(&"</script><b>").unwrap();
        assert!(!s.contains('<'));
    }
}
