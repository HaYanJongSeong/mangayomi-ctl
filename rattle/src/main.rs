//! mgctl (Rattle build) — direct-Isar database CLI for Mangayomi Glitch.

mod backup;
mod cmds;
mod db;
mod ext;
mod ffi;
mod json;
mod obj;
mod schema_data;
mod util;

use std::env;
use std::fs;
use std::process;

use crate::db::Db;

const VERSION: &str = "0.2.1";

const USAGE: &str = "mgctl — Direct-Database CLI for Mangayomi Glitch (Rattle build)

Usage: mgctl [--dir <DBDIR>] [--backup-dir <DIR>] <COMMAND>

Commands:
  status                 Show database summary
  nsfw <on|off>          Set settings.showNSFW
  repos                  List configured extension repositories
  install <BACKUP_JSON>  Merge extensions and repositories from a backup JSON
  add-ext <FILE.js> [--name N] [--lang L] [--type manga|anime|novel] [--base-url U] [--icon-url U] [--nsfw] [--force]
                         Register a local extension from a JS file
  rm-ext <NAME|ID>       Delete a source by name substring or exact id
  cleanup-lang <JSON> [LANG]  Delete added extensions in JSON whose lang is not LANG (default ko)
  add-repo <manga|anime|novel> <NAME> <WEBSITE> <JSON_URL>
                         Add an extension repository to settings
  rm-repo <JSON_URL>     Remove repository entries by jsonUrl
  search <TEXT> [LIMIT]  Search sources by name
  verify                 Run isar database verification
  backup [DEST]          Copy the database file to a backup

Options:
  --dir <DBDIR>          Isar database directory (env: MGCTL_DIR)
  --backup-dir <DIR>     Backup directory for writes (default: <dir>/backups)
  -h, --help             Show this help
  -V, --version          Show the version";

fn main() {
    match run() {
        Ok(()) => {}
        Err(err) => {
            eprintln!("mgctl: {}", err);
            process::exit(1);
        }
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().collect();
    let mut dir_opt: Option<String> = None;
    let mut backup_opt: Option<String> = None;
    let mut command = String::new();
    let mut rest: Vec<String> = Vec::new();
    let mut i: usize = 1;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--dir" {
            if i + 1 >= args.len() {
                return Err(String::from("--dir needs a value"));
            }
            dir_opt = Some(args[i + 1].as_str().to_string());
            i += 2;
            continue;
        }
        if arg == "--backup-dir" {
            if i + 1 >= args.len() {
                return Err(String::from("--backup-dir needs a value"));
            }
            backup_opt = Some(args[i + 1].as_str().to_string());
            i += 2;
            continue;
        }
        if arg == "--help" || arg == "-h" {
            println!("{}", USAGE);
            return Ok(());
        }
        if arg == "--version" || arg == "-V" {
            println!("mgctl {}", VERSION);
            return Ok(());
        }
        if command.len() == 0 {
            command = arg.to_string();
        } else {
            rest.push(arg.to_string());
        }
        i += 1;
    }

    if command.len() == 0 {
        println!("{}", USAGE);
        return Ok(());
    }

    let dir = match dir_opt {
        Some(d) => d,
        None => default_db_dir(),
    };
    let backup_dir = match backup_opt {
        Some(d) => d,
        None => format!("{}/backups", dir),
    };
    let write_op = command.as_str() == "nsfw" || command.as_str() == "install"
        || command.as_str() == "add-ext" || command.as_str() == "rm-ext"
        || command.as_str() == "cleanup-lang" || command.as_str() == "add-repo"
        || command.as_str() == "rm-repo";
    let _lock_fd: i32 = if write_op {
        backup::lock_db(dir.as_str())?
    } else {
        -1
    };
    backup::ensure_db_free(dir.as_str())?;

    if command.as_str() == "backup" {
        let target = if rest.len() > 0 {
            copy_db_to(dir.as_str(), rest[0].as_str())?;
            rest[0].as_str().to_string()
        } else {
            backup::backup_db(dir.as_str(), backup_dir.as_str())?
        };
        println!("backup: {}", target);
        return Ok(());
    }

    let mut backup_path = String::new();
    if write_op {
        backup_path = backup::backup_db(dir.as_str(), backup_dir.as_str())?;
        println!("backup: {}", backup_path);
    }

    let db = match Db::open(dir.as_str()) {
        Ok(db) => db,
        Err(first) => {
            if write_op {
                std::thread::sleep(std::time::Duration::from_millis(400));
                match Db::open(dir.as_str()) {
                    Ok(db) => db,
                    Err(second) => return Err(format!("{}; after retry: {}", first, second)),
                }
            } else {
                return Err(first);
            }
        }
    };
    if command.as_str() == "status" {
        cmds::status(&db)
    } else if command.as_str() == "nsfw" {
        if rest.len() < 1 {
            return Err(String::from("usage: mgctl nsfw on|off"));
        }
        let word = rest[0].as_str();
        let on = if word == "on" || word == "true" {
            true
        } else if word == "off" || word == "false" {
            false
        } else {
            return Err(format!("unknown nsfw value `{}` (use on|off)", word));
        };
        cmds::set_nsfw(&db, on)
    } else if command.as_str() == "repos" {
        cmds::repos(&db)
    } else if command.as_str() == "search" {
        if rest.len() < 1 {
            return Err(String::from("usage: mgctl search <text>"));
        }
        let limit: usize = if rest.len() >= 2 {
            match rest[1].as_str().parse::<usize>() {
                Ok(v) => v,
                Err(_) => 60,
            }
        } else {
            60
        };
        cmds::search(&db, rest[0].as_str(), limit)
    } else if command.as_str() == "verify" {
        cmds::verify(&db)
    } else if command.as_str() == "install" {
        if rest.len() < 1 {
            return Err(String::from("usage: mgctl install <backup.json>"));
        }
        let report = cmds::install(&db, rest[0].as_str())?;
        cmds::print_install(&report, backup_path.as_str());
        Ok(())
    } else if command.as_str() == "add-ext" {
        let ext_args = parse_add_ext_args(&rest)?;
        ext::add_ext(&db, &ext_args)
    } else if command.as_str() == "rm-ext" {
        if rest.len() < 1 {
            return Err(String::from("usage: mgctl rm-ext <name|id>"));
        }
        ext::rm_ext(&db, rest[0].as_str())
    } else if command.as_str() == "cleanup-lang" {
        if rest.len() < 1 {
            return Err(String::from("usage: mgctl cleanup-lang <backup.json> [keepLang]"));
        }
        let keep = if rest.len() >= 2 { rest[1].as_str() } else { "ko" };
        ext::cleanup_lang(&db, rest[0].as_str(), keep)
    } else if command.as_str() == "add-repo" {
        if rest.len() < 4 {
            return Err(String::from(
                "usage: mgctl add-repo <manga|anime|novel> <name> <website> <jsonUrl>",
            ));
        }
        cmds::add_repo(&db, rest[0].as_str(), rest[1].as_str(), rest[2].as_str(), rest[3].as_str())
    } else if command.as_str() == "rm-repo" {
        if rest.len() < 1 {
            return Err(String::from("usage: mgctl rm-repo <jsonUrl>"));
        }
        cmds::rm_repo(&db, rest[0].as_str())
    } else {
        Err(format!("unknown command `{}`\n{}", command, USAGE))
    }
}

fn parse_add_ext_args(rest: &Vec<String>) -> Result<ext::AddExtArgs, String> {
    let mut args = ext::AddExtArgs {
        file: String::new(),
        name: String::new(),
        lang: String::new(),
        kind: -1,
        base_url: String::new(),
        icon_url: String::new(),
        nsfw: false,
        force: false,
    };
    let mut i: usize = 0;
    while i < rest.len() {
        let tok = rest[i].as_str();
        if tok == "--name" || tok == "--lang" || tok == "--type" || tok == "--base-url" || tok == "--icon-url" {
            if i + 1 >= rest.len() {
                return Err(format!("{} needs a value", tok));
            }
            let val = rest[i + 1].as_str();
            if tok == "--name" {
                args.name = val.to_string();
            } else if tok == "--lang" {
                args.lang = val.to_string();
            } else if tok == "--type" {
                if val == "manga" {
                    args.kind = 0;
                } else if val == "anime" {
                    args.kind = 1;
                } else if val == "novel" {
                    args.kind = 2;
                } else {
                    return Err(format!("unknown --type `{}` (use manga|anime|novel)", val));
                }
            } else if tok == "--base-url" {
                args.base_url = val.to_string();
            } else {
                args.icon_url = val.to_string();
            }
            i += 2;
            continue;
        }
        if tok == "--nsfw" {
            args.nsfw = true;
            i += 1;
            continue;
        }
        if tok == "--force" {
            args.force = true;
            i += 1;
            continue;
        }
        if tok.starts_with("--") {
            return Err(format!("unknown option `{}`", tok));
        }
        if args.file.len() == 0 {
            args.file = tok.to_string();
        }
        i += 1;
    }
    if args.file.len() == 0 {
        return Err(String::from(
            "usage: mgctl add-ext <file.js> [--name N] [--lang L] [--type manga|anime|novel] [--base-url U] [--icon-url U] [--nsfw] [--force]",
        ));
    }
    Ok(args)
}

fn copy_db_to(dir: &str, dest: &str) -> Result<(), String> {
    let src = format!("{}/{}", dir, backup::DB_FILE);
    let bytes = match fs::read(src.as_str()) {
        Ok(b) => b,
        Err(e) => return Err(format!("cannot read {}: {}", src, e)),
    };
    match fs::write(dest, &bytes) {
        Ok(()) => Ok(()),
        Err(e) => Err(format!("cannot write {}: {}", dest, e)),
    }
}

fn path_is_dir(path: &str) -> bool {
    match fs::metadata(path) {
        Ok(meta) => meta.is_dir(),
        Err(_) => false,
    }
}

fn default_db_dir() -> String {
    match env::var("MGCTL_DIR") {
        Ok(v) => return v,
        Err(_) => {}
    }
    let home = match env::var("HOME") {
        Ok(v) => v,
        Err(_) => String::from("."),
    };
    let docs = xdg_documents_dir(home.as_str());
    let primary = format!("{}/Mangayomi/databases", docs);
    let fallback1 = format!("{}/문서/Mangayomi/databases", home);
    let fallback2 = format!("{}/Documents/Mangayomi/databases", home);
    if path_is_dir(primary.as_str()) {
        return primary;
    }
    if path_is_dir(fallback1.as_str()) {
        return fallback1;
    }
    if path_is_dir(fallback2.as_str()) {
        return fallback2;
    }
    primary
}

fn xdg_documents_dir(home: &str) -> String {
    let cfg = format!("{}/.config/user-dirs.dirs", home);
    let fallback = format!("{}/Documents", home);
    let raw = match fs::read_to_string(cfg.as_str()) {
        Ok(r) => r,
        Err(_) => return fallback,
    };
    let bytes = raw.as_bytes();
    let mut offset: usize = 0;
    while offset < bytes.len() {
        let mut end = offset;
        while end < bytes.len() && bytes[end] != b'\n' {
            end += 1;
        }
        let line = raw[offset..end].trim();
        offset = end + 1;
        if line.starts_with("XDG_DOCUMENTS_DIR=") {
            let mut value = line["XDG_DOCUMENTS_DIR=".len()..].trim();
            let vb = value.as_bytes();
            if vb.len() >= 2 && vb[0] == b'"' && vb[vb.len() - 1] == b'"' {
                value = &value[1..value.len() - 1];
            }
            if value.starts_with("$HOME/") {
                let rest = &value["$HOME/".len()..];
                return format!("{}/{}", home, rest);
            }
            if value.starts_with('/') {
                return value.to_string();
            }
        }
    }
    fallback
}
