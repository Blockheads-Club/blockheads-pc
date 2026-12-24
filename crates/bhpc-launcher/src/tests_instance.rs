//! Tests for the data folder lock.

use crate::instance::{DataLock, LockError, LOCK_FILE};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Names the folder [`holds_a_folder_for_another_test`] takes when this test binary runs as the other game.
const HOLD: &str = "BHPC_TEST_HOLD_DATA";

/// Whether `root` can be taken, allowing a moment for a hold that was just dropped: a program another test starts
/// right then keeps this process's open files, the lock file too, until it has replaced itself.
fn free_soon(root: &Path) -> bool {
    (0..300).any(|_| {
        let free = DataLock::acquire(root).is_ok();
        if !free {
            std::thread::sleep(Duration::from_millis(10));
        }
        free
    })
}

#[test]
fn a_data_folder_takes_one_game_at_a_time() {
    let t = tempfile::tempdir().unwrap();
    let first = DataLock::acquire(t.path()).expect("a free folder");
    assert!(t.path().join(LOCK_FILE).is_file());
    let refused = DataLock::acquire(t.path()).err().expect("the folder is taken");
    assert!(matches!(&refused, LockError::InUse(dir) if dir == t.path()), "{refused:?}");
    let text = refused.to_string();
    assert!(text.contains("already using the data folder") && text.contains(&t.path().display().to_string()), "{text}");
    // Another folder is another matter.
    let other = tempfile::tempdir().unwrap();
    assert!(DataLock::acquire(other.path()).is_ok());
    // The hold ends with its owner; the file it leaves behind keeps nobody out.
    drop(first);
    assert!(t.path().join(LOCK_FILE).is_file());
    assert!(free_soon(t.path()));
}

#[test]
fn a_folder_that_cannot_hold_the_lock_file_is_an_io_error() {
    let t = tempfile::tempdir().unwrap();
    let failed = DataLock::acquire(&t.path().join("missing")).err().expect("no such folder");
    assert!(matches!(failed, LockError::Io(_)), "{failed:?}");
    assert!(failed.to_string().starts_with("cannot lock the data folder: "), "{failed}");
}

/// The other game of [`another_process_keeps_the_folder_until_it_ends`]: takes the folder, says so and holds it
/// until its input ends. Does nothing in a normal test run.
#[test]
fn holds_a_folder_for_another_test() {
    let Some(dir) = std::env::var_os(HOLD) else { return };
    let _held = DataLock::acquire(Path::new(&dir)).expect("the folder is free");
    println!("\nholding");
    let _ = std::io::stdin().lock().lines().next();
}

/// The hold is the operating system's: it keeps other processes out and ends when its process does.
#[test]
fn another_process_keeps_the_folder_until_it_ends() {
    let t = tempfile::tempdir().unwrap();
    let mut other = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests_instance::holds_a_folder_for_another_test", "--nocapture", "--test-threads", "1"])
        .env(HOLD, t.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(other.stdout.take().unwrap()).lines().map_while(Result::ok);
    assert!(said.any(|l| l == "holding"), "the other process took the folder");
    assert!(matches!(DataLock::acquire(t.path()), Err(LockError::InUse(_))));
    other.stdin.take().unwrap().write_all(b"\n").unwrap();
    // The rest of what it prints is read too: a closed pipe would fail its test run.
    said.for_each(drop);
    assert!(other.wait().unwrap().success());
    assert!(DataLock::acquire(t.path()).is_ok());
}
