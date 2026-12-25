//! `bhpc-run backups ...`: lists the kept world backups, makes them now, or puts one back.

use crate::backup::{Outcome, WorldBackups};
use bhpc_vfs::DataDirs;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

pub const USAGE: &str = "usage: bhpc-run backups [--data-dir DIR]               list the kept world backups
       bhpc-run backups now [--data-dir DIR]           back up every world now
       bhpc-run backups restore NAME [--data-dir DIR]  put a backup back (quit the game first)
The launcher's data folder is used without --data-dir; --config FILE (launcher.toml) names it too.";

pub struct Cli;

impl Cli {
    /// Exit code: 0 done, 1 a backup could not be made or put back, 2 wrong usage.
    pub fn run(args: &[String], out: &mut dyn Write, err: &mut dyn Write) -> u8 {
        let folder = args.iter().position(|a| a == "--data-dir").and_then(|i| args.get(i + 1));
        let dirs = crate::apkrun::data_dirs(folder.map(Path::new), DataDirs::platform_default());
        let backups = WorldBackups::for_data(&dirs);
        match args.first().map(String::as_str).filter(|verb| !verb.starts_with("--")) {
            None => Self::list(&backups, out),
            Some("now") => Self::now(&backups, out, err),
            Some("restore") => Self::restore(&backups, args.get(1), out, err),
            Some(_) => Self::usage(err),
        }
    }

    fn usage(err: &mut dyn Write) -> u8 {
        let _ = writeln!(err, "{USAGE}");
        2
    }

    fn age(age: Option<Duration>) -> String {
        match age.map(|a| a.as_secs()) {
            None => "at an unknown time".to_string(),
            Some(s) if s < 120 => format!("{s} s ago"),
            Some(s) if s < 7200 => format!("{} min ago", s / 60),
            Some(s) if s < 172_800 => format!("{} h ago", s / 3600),
            Some(s) => format!("{} days ago", s / 86400),
        }
    }

    fn list(backups: &WorldBackups, out: &mut dyn Write) -> u8 {
        let kept = backups.list();
        if kept.is_empty() {
            let _ = writeln!(out, "no backups yet in {}", backups.store().display());
        }
        for copy in kept {
            let _ = writeln!(out, "{}  {:.1} MB  saved {}", copy.unit, copy.bytes as f64 / 1e6, Self::age(copy.age));
        }
        0
    }

    fn now(backups: &WorldBackups, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
        let mut code = 0;
        for (unit, outcome) in backups.run() {
            match outcome {
                Ok(Outcome::Saved) => drop(writeln!(out, "{unit}: saved")),
                Ok(Outcome::Unchanged) => drop(writeln!(out, "{unit}: already up to date")),
                Err(e) => {
                    let _ = writeln!(err, "{unit}: no new backup: {e}");
                    code = 1;
                }
            }
        }
        code
    }

    fn restore(backups: &WorldBackups, name: Option<&String>, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
        let Some(name) = name.filter(|name| !name.starts_with("--")) else {
            return Self::usage(err);
        };
        match backups.restore(name) {
            Ok(Some(replaced)) => {
                let _ = writeln!(out, "restored {name}; the world it replaced is in {}", replaced.display());
                0
            }
            Ok(None) => {
                let _ = writeln!(out, "restored {name}");
                0
            }
            Err(e) => {
                let _ = writeln!(err, "bhpc-run backups: {e}");
                1
            }
        }
    }
}
