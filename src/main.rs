//! mgctl — direct-Isar database CLI for Mangayomi Glitch.

mod backup;
mod commands;
mod db;
mod ext;
mod install;
mod object;
mod schema;
mod sys;
mod verify_all;
mod video;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::Value;

use crate::db::Db;

const EMBEDDED_ISAR: &[u8] = include_bytes!("../vendor/libisar.so");

#[derive(Parser)]
#[command(
    name = "mgctl",
    version,
    about = "Direct-Database CLI for Mangayomi Glitch"
)]
struct Cli {
    /// Isar database directory (env: `MGCTL_DIR`)
    #[arg(long, global = true, env = "MGCTL_DIR")]
    dir: Option<PathBuf>,
    /// Path to `libisar.so` (env: `MGCTL_LIBISAR`; default: beside binary or embedded)
    #[arg(long, global = true, env = "MGCTL_LIBISAR")]
    libisar: Option<PathBuf>,
    /// Directory for automatic backups before writes (default: <dir>/backups)
    #[arg(long, global = true)]
    backup_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show database summary
    Status,
    /// Set settings.showNSFW
    Nsfw {
        /// on or off
        #[arg(value_enum)]
        value: Toggle,
    },
    /// List configured extension repositories
    Repos,
    /// Merge extensions and repositories from a backup JSON
    Install {
        /// Path to the Mangayomi backup/merge JSON
        json: PathBuf,
    },
    /// Search sources by name
    Search {
        text: String,
        #[arg(long, default_value_t = 60)]
        limit: usize,
    },
    /// Run isar database verification
    Verify,
    /// Copy the database file to a backup
    Backup {
        /// Destination file, or existing directory for a timestamped copy
        dest: Option<PathBuf>,
    },
    /// Register a local extension from a JavaScript file
    AddExt {
        /// Path to the extension .js file
        file: PathBuf,
        /// Override the extension name
        #[arg(long)]
        name: Option<String>,
        /// Override the language code (default: from JS or ko)
        #[arg(long)]
        lang: Option<String>,
        /// Override the content type
        #[arg(long = "type", value_enum)]
        kind: Option<Kind>,
        /// Override the base URL
        #[arg(long = "base-url")]
        base_url: Option<String>,
        /// Override the icon URL
        #[arg(long = "icon-url")]
        icon_url: Option<String>,
        /// Mark the extension as NSFW
        #[arg(long)]
        nsfw: bool,
        /// Replace a non-local (official/repository) source with the same name
        #[arg(long)]
        force: bool,
    },
    /// Delete a source by exact id or name substring
    RmExt {
        /// Source id (digits) or part of the source name
        target: String,
    },
    /// Delete added extensions from a backup JSON whose lang is not the kept lang
    CleanupLang {
        /// Backup JSON with an `extensions` array
        json: PathBuf,
        /// Language to keep
        #[arg(default_value = "ko")]
        lang: String,
    },
    /// Add an extension repository to settings
    AddRepo {
        /// manga, anime or novel
        #[arg(value_enum)]
        kind: Kind,
        name: String,
        website: String,
        /// Repository index JSON URL
        json_url: String,
    },
    /// Remove extension repository entries by jsonUrl
    RmRepo {
        /// Repository index JSON URL
        json_url: String,
    },
    /// Check one video URL with pure-Rust HTTP (UA-only + UA/Referer) and decode
    CheckVideo {
        /// Video or playlist URL (http/https)
        url: String,
        /// Referer header for the second probe (default: URL origin + /)
        #[arg(long)]
        referer: Option<String>,
        /// User-Agent header (default: Chrome desktop UA)
        #[arg(long)]
        ua: Option<String>,
        /// Per-request timeout in seconds
        #[arg(long, default_value_t = 20)]
        timeout: u64,
        /// Skip the external ffprobe/ffmpeg decode gate
        #[arg(long)]
        no_decode: bool,
        /// Transport retry count for connection resets
        #[arg(long, default_value_t = 3)]
        retries: u32,
        /// Extra request header as "Name: Value" (repeatable, e.g. Cookie)
        #[arg(long = "header")]
        headers: Vec<String>,
    },
    /// Verify every DB added=true video extension using existing harness URLs
    VerifyAll {
        /// Directory with extensions/ko/*.js
        #[arg(long = "ext-dir")]
        ext_dir: Option<PathBuf>,
        /// Harness result directory (repeatable; default: known scratch dirs)
        #[arg(long = "results")]
        results: Vec<PathBuf>,
        /// Parallel workers (default 24)
        #[arg(long, default_value_t = 24)]
        workers: usize,
        /// Write the full matrix as JSON to this file
        #[arg(long = "json")]
        json_out: Option<PathBuf>,
        /// Per-request timeout in seconds
        #[arg(long, default_value_t = 20)]
        timeout: u64,
        /// Skip the external ffprobe/ffmpeg decode gate
        #[arg(long)]
        no_decode: bool,
        /// How many URLs per extension to test
        #[arg(long = "urls-per-ext", default_value_t = 1)]
        urls_per_ext: usize,
        /// Only verify extensions whose name contains this text
        #[arg(long)]
        filter: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Kind {
    Manga,
    Anime,
    Novel,
}

impl Kind {
    fn index(self) -> usize {
        match self {
            Self::Manga => 0,
            Self::Anime => 1,
            Self::Novel => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Manga => "manga",
            Self::Anime => "anime",
            Self::Novel => "novel",
        }
    }

    fn from_item_type(value: i64) -> Option<Self> {
        match value {
            0 => Some(Self::Manga),
            1 => Some(Self::Anime),
            2 => Some(Self::Novel),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Toggle {
    #[value(alias = "true")]
    On,
    #[value(alias = "false")]
    Off,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("mgctl: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let db_dir = cli.dir.unwrap_or_else(default_db_dir);
    let backup_dir = cli.backup_dir.unwrap_or_else(|| db_dir.join("backups"));
    let command = cli.command;

    if let Command::Backup { dest } = &command {
        backup::ensure_db_free(&db_dir)?;
        let path = copy_backup(&db_dir, &backup_dir, dest.clone())?;
        println!("backup: {}", path.display());
        return Ok(());
    }

    if let Command::CheckVideo {
        url,
        referer,
        ua,
        timeout,
        no_decode,
        retries,
        headers,
    } = &command
    {
        let parsed = parse_header_args(headers)?;
        video::check_video_command(
            url,
            referer.clone(),
            ua.clone(),
            *timeout,
            !*no_decode,
            *retries,
            parsed,
        )?;
        return Ok(());
    }

    let write_op = matches!(
        &command,
        Command::Nsfw { .. }
            | Command::Install { .. }
            | Command::AddExt { .. }
            | Command::RmExt { .. }
            | Command::CleanupLang { .. }
            | Command::AddRepo { .. }
            | Command::RmRepo { .. }
    );
    let _lock = if write_op {
        Some(backup::lock_db(&db_dir)?)
    } else {
        None
    };
    backup::ensure_db_free(&db_dir)?;
    let backup_path = if write_op {
        let path = backup::backup_db(&db_dir, &backup_dir)?;
        println!("backup: {}", path.display());
        path
    } else {
        PathBuf::new()
    };

    let libisar = resolve_libisar(cli.libisar)?;
    let db = open_db(&libisar, &db_dir, write_op)?;
    match command {
        Command::Status => commands::status(&db),
        Command::Nsfw { value } => commands::set_nsfw(&db, matches!(value, Toggle::On)),
        Command::Repos => commands::repos(&db),
        Command::Install { json } => {
            let payload = read_json(&json)?;
            commands::install(&db, &payload, &backup_path)
        }
        Command::Search { text, limit } => commands::search(&db, &text, limit),
        Command::Verify => commands::verify(&db),
        Command::Backup { .. } | Command::CheckVideo { .. } => Ok(()),
        Command::AddExt {
            file,
            name,
            lang,
            kind,
            base_url,
            icon_url,
            nsfw,
            force,
        } => {
            let options = ext::AddExtOptions {
                name,
                lang,
                kind,
                base_url,
                icon_url,
                nsfw,
                force,
            };
            ext::add_ext(&db, &file, &options).with_context(|| {
                format!(
                    "add-ext failed and was rolled back; backup kept at {}",
                    backup_path.display()
                )
            })
        }
        Command::RmExt { target } => ext::rm_ext(&db, &target).with_context(|| {
            format!(
                "rm-ext failed and was rolled back; backup kept at {}",
                backup_path.display()
            )
        }),
        Command::CleanupLang { json, lang } => {
            let payload = read_json(&json)?;
            ext::cleanup_lang(&db, &payload, &lang)
                .map(|_| ())
                .with_context(|| {
                    format!(
                        "cleanup-lang failed and was rolled back; backup kept at {}",
                        backup_path.display()
                    )
                })
        }
        Command::AddRepo {
            kind,
            name,
            website,
            json_url,
        } => commands::add_repo(&db, kind, &name, &website, &json_url).with_context(|| {
            format!(
                "add-repo failed and was rolled back; backup kept at {}",
                backup_path.display()
            )
        }),
        Command::RmRepo { json_url } => {
            commands::rm_repo(&db, &json_url)
                .map(|_| ())
                .with_context(|| {
                    format!(
                        "rm-repo failed and was rolled back; backup kept at {}",
                        backup_path.display()
                    )
                })
        }
        Command::VerifyAll {
            ext_dir,
            results,
            workers,
            json_out,
            timeout,
            no_decode,
            urls_per_ext,
            filter,
        } => {
            let args = verify_all::VerifyAllArgs {
                ext_dir: ext_dir.clone().unwrap_or_else(default_ext_dir),
                results: results.clone(),
                workers,
                json_out: json_out.clone(),
                timeout_secs: timeout,
                no_decode,
                urls_per_ext: urls_per_ext.max(1),
                filter: filter.clone(),
            };
            verify_all::verify_all_command(&db, &args)
        }
    }
}

/// Opens the database, retrying once after a short pause for serialized writes.
fn open_db(libisar: &Path, db_dir: &Path, retry: bool) -> Result<Db> {
    match Db::open(libisar, db_dir) {
        Ok(db) => Ok(db),
        Err(first) if retry => {
            std::thread::sleep(std::time::Duration::from_millis(400));
            Db::open(libisar, db_dir).map_err(|second| {
                first.context(format!("retry after 400ms also failed: {second:#}"))
            })
        }
        Err(err) => Err(err),
    }
}

fn copy_backup(db_dir: &Path, backup_dir: &Path, dest: Option<PathBuf>) -> Result<PathBuf> {
    match dest {
        Some(path) if path.is_dir() => backup::backup_db(db_dir, &path),
        Some(path) => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("cannot create {}", parent.display()))?;
            }
            fs::copy(db_dir.join(backup::DB_FILE), &path)
                .with_context(|| format!("cannot copy database to {}", path.display()))?;
            Ok(path)
        }
        None => backup::backup_db(db_dir, backup_dir),
    }
}

fn read_json(path: &Path) -> Result<Value> {
    let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("{} is not valid JSON", path.display()))
}

fn parse_header_args(headers: &[String]) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for raw in headers {
        let Some((name, value)) = raw.split_once(':') else {
            bail!("header must be \"Name: Value\": {raw}");
        };
        let name = name.trim();
        if name.is_empty() {
            bail!("header name is empty: {raw}");
        }
        out.push((name.to_owned(), value.trim().to_owned()));
    }
    Ok(out)
}

fn default_ext_dir() -> PathBuf {
    if let Some(value) = std::env::var_os("MGCTL_EXT_DIR") {
        return PathBuf::from(value);
    }
    let home = home_dir();
    let candidates = [
        PathBuf::from("extensions/ko"),
        PathBuf::from("../extensions/ko"),
        PathBuf::from("../../extensions/ko"),
        home.join("ShareDrive/Hermes/.hermes/tools/mangayomi-ctl/extensions/ko"),
    ];
    for candidate in candidates {
        if candidate.is_dir() {
            return candidate;
        }
    }
    home.join("ShareDrive/Hermes/.hermes/tools/mangayomi-ctl/extensions/ko")
}

fn resolve_libisar(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path);
        }
        bail!("libisar not found at {}", path.display());
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("libisar.so");
            if sibling.is_file() {
                return Ok(sibling);
            }
        }
    }
    extract_embedded_libisar()
}

fn extract_embedded_libisar() -> Result<PathBuf> {
    let dir = cache_dir().join("mgctl");
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let hash = fnv1a64(EMBEDDED_ISAR);
    let path = dir.join(format!("libisar-{hash:016x}.so"));
    if !path.is_file() {
        let tmp = dir.join(format!(".libisar-{}.tmp", std::process::id()));
        fs::write(&tmp, EMBEDDED_ISAR)
            .with_context(|| format!("cannot write {}", tmp.display()))?;
        fs::rename(&tmp, &path)
            .with_context(|| format!("cannot move {} to {}", tmp.display(), path.display()))?;
    }
    Ok(path)
}

fn cache_dir() -> PathBuf {
    if let Some(value) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(value);
    }
    home_dir().join(".cache")
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

fn default_db_dir() -> PathBuf {
    let home = home_dir();
    let docs = xdg_documents_dir(&home).unwrap_or_else(|| home.join("Documents"));
    let primary = docs.join("Mangayomi").join("databases");
    let fallbacks = [
        home.join("문서").join("Mangayomi").join("databases"),
        home.join("Documents").join("Mangayomi").join("databases"),
    ];
    for candidate in std::iter::once(&primary).chain(fallbacks.iter()) {
        if candidate.is_dir() {
            return candidate.clone();
        }
    }
    primary
}

fn xdg_documents_dir(home: &Path) -> Option<PathBuf> {
    let raw = fs::read_to_string(home.join(".config/user-dirs.dirs")).ok()?;
    for line in raw.lines() {
        let Some(rest) = line.trim().strip_prefix("XDG_DOCUMENTS_DIR=") else {
            continue;
        };
        let value = rest.trim().trim_matches('"');
        if let Some(rel) = value.strip_prefix("$HOME/") {
            return Some(home.join(rel));
        }
        if value.starts_with('/') {
            return Some(PathBuf::from(value));
        }
    }
    None
}

fn fnv1a64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in data {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::{fnv1a64, xdg_documents_dir};
    use std::fs;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn fnv1a64_matches_known_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    #[test]
    fn reads_xdg_documents_dir_from_user_dirs() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("mgctl-home-{}-{nanos}", std::process::id()));
        fs::create_dir_all(home.join(".config")).unwrap();
        fs::write(
            home.join(".config/user-dirs.dirs"),
            "XDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOCUMENTS_DIR=\"$HOME/문서\"\n",
        )
        .unwrap();
        assert_eq!(xdg_documents_dir(&home), Some(home.join("문서")));
        assert_eq!(xdg_documents_dir(Path::new("/nonexistent-home")), None);
        fs::remove_dir_all(&home).unwrap();
    }
}
