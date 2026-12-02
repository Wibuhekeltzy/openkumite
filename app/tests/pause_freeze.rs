//! The pause holds the whole picture: a fight paused mid-hit shows the same picture, pixel for pixel, 300 frames on
//! (the fighters, the effects, the arena's people and weather, the HUD). Tekken 3 on OPENKUMITE_ASSETS, Tekken Tag on
//! OK_TTT_ASSETS; each skipped without its assets or a GPU. START in the round's call opens no pause.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // tests: a failure stops them

use std::path::PathBuf;
use std::process::Command;

/// `args` run headless with `keys` for `frames` frames: the picture (None: no assets or no GPU).
fn shot(env: &str, save: &std::path::Path, args: &[&str], keys: &str, frames: u32) -> Option<Vec<u8>> {
    let Some(assets) = std::env::var_os(env).map(PathBuf::from).filter(|a| kumite_assets::Assets::new(a).is_ok()) else {
        eprintln!("skipping: no {env}");
        return None;
    };
    std::fs::create_dir_all(save).unwrap();
    let (out, n) = (save.join(format!("{frames}_{}.png", keys.len())), frames.to_string());
    let o = Command::new(env!("CARGO_BIN_EXE_openkumite"))
        .arg("--assets")
        .arg(&assets)
        .args(args)
        .args(["--keys", keys, "--frames", &n, "--shot"])
        .arg(&out)
        .env("OPENKUMITE_SAVE_DIR", save)
        .output()
        .unwrap();
    let png = std::fs::read(&out).ok();
    if png.is_none() {
        eprintln!("skipping: no picture (a GPU?):\n{}", String::from_utf8_lossy(&o.stderr));
    }
    png
}

fn save_dir(name: &str) -> PathBuf {
    let save = std::env::temp_dir().join(format!("openkumite_pause_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&save);
    save
}

/// `args` run headless with START pressed at step `at`: the pictures at `at + 1` and `at + 301` frames.
fn paused_shots(env: &str, name: &str, at: u32, args: &[&str]) {
    let (save, keys) = (save_dir(name), format!("{at}:start"));
    let Some(first) = shot(env, &save, args, &keys, at + 1) else { return };
    assert!(Some(first) == shot(env, &save, args, &keys, at + 301), "{name}: the paused picture changed (see {})", save.display());
    let _ = std::fs::remove_dir_all(&save);
}

/// START in the round's call (before FIGHT!): no pause, the same picture as without it.
fn no_pause_in_the_call(env: &str, name: &str, args: &[&str]) {
    let save = save_dir(name);
    let Some(pressed) = shot(env, &save, args, "30:start", 60) else { return };
    assert!(Some(pressed) == shot(env, &save, args, "", 60), "{name}: START in the call paused (see {})", save.display());
    let _ = std::fs::remove_dir_all(&save);
}

/// Devil's beam striking on the temple arena (its steam, its people walking).
#[test]
fn tekken_tag_pause_holds_the_picture() {
    paused_shots("OK_TTT_ASSETS", "ttt", 239, &["--mode", "vs", "--player", "devilangel", "--opponent", "hwoarang", "--stage", "4", "--p1", "n*200,n+1+2*2,n*60"]);
}

/// The CPUs fighting, paused on a hit.
#[test]
fn tekken3_pause_holds_the_picture() {
    paused_shots("OPENKUMITE_ASSETS", "t3", 601, &["--mode", "vs", "--player", "paul", "--opponent", "hwoarang", "--ai", "1,2", "--seed", "1"]);
}

#[test]
fn tekken3_no_pause_in_the_call() {
    no_pause_in_the_call("OPENKUMITE_ASSETS", "t3_call", &["--mode", "vs", "--player", "paul", "--opponent", "hwoarang", "--ai", "1,2", "--seed", "1"]);
}

#[test]
fn tekken_tag_no_pause_in_the_call() {
    no_pause_in_the_call("OK_TTT_ASSETS", "ttt_call", &["--mode", "vs", "--player", "devilangel", "--opponent", "hwoarang", "--stage", "4"]);
}
