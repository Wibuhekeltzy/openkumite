//! Every arena of every game shows both fighters' shadows on its floor: each arena installed (Tekken 3's stages and
//! its packs' (Tekken 2's), the arcade pack's in their place; Tekken Tag's arenas and the arcade pack's among them)
//! plays a VS fight with P1 in a jump and P2 standing, shot with and without the shadows (`--no-shadows`); about each
//! fighter's shadow (from the floor under its hips to where the light carries them onto the floor: the log's
//! `shadow spots`) the floor darkens. On a game data root with its packs (OPENKUMITE_ASSETS); each game skipped
//! without its data, all without a GPU.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)] // tests: a failure stops them

use std::path::{Path, PathBuf};
use std::process::Command;

/// The pixels (of the 640 x 480 picture) the shadow darkens about each fighter at least.
const DARKENED: usize = 40;

/// The fighters: Paul jumps, King stands.
const PAUL: &[&str] = &["--player", "Paul"];
const KING: &[&str] = &["--opponent", "King"];

fn root() -> Option<PathBuf> {
    let a = std::env::var_os("OPENKUMITE_ASSETS").map(PathBuf::from).filter(|a| kumite_assets::Assets::new(a).is_ok());
    if a.is_none() {
        eprintln!("skipping: no OPENKUMITE_ASSETS");
    }
    a
}

/// The ids of the stages in `json` (a stages.json, the first there), Force's left out (its fighters cast blobs).
fn stage_ids(json: &[PathBuf]) -> Vec<String> {
    let Some(j) = json.iter().find_map(|p| std::fs::read(p).ok()) else { return Vec::new() };
    let j: serde_json::Value = serde_json::from_slice(&j).unwrap();
    let force = |s: &serde_json::Value| s["name"].as_str().is_some_and(|n| n.starts_with("Tekken Force"));
    j["stages"].as_array().unwrap().iter().filter(|s| !force(s)).map(|s| s["id"].to_string()).collect()
}

/// The arcade pack's stages (their numbers) under ROOT.
fn arcade_stages(root: &Path) -> Vec<usize> {
    (0..100).filter(|n| root.join(format!("packs/t3arcade/assets/arcade/stage_{n:02}.glb")).is_file()).collect()
}

/// The picture (RGBA) and the fighters' shadow spots of one shot.
fn shot(root: &Path, save: &Path, args: &[&str], shadows: bool) -> Option<(Vec<u8>, Vec<[[f32; 2]; 2]>)> {
    let out = save.join(if shadows { "on.png" } else { "off.png" });
    let o = Command::new(env!("CARGO_BIN_EXE_openkumite"))
        .arg("--assets")
        .arg(root)
        .args(["--mode", "vs", "--p1", "n*200,u*25,n*300", "--frames", "232", "--size", "640x480"])
        .args(args)
        .args(if shadows { &[][..] } else { &["--no-shadows"][..] })
        .arg("--shot")
        .arg(&out)
        .env("OPENKUMITE_SAVE_DIR", save)
        .env("RUST_LOG", "info")
        .output()
        .unwrap();
    let log = String::from_utf8_lossy(&o.stderr);
    let Ok(file) = std::fs::File::open(&out) else {
        eprintln!("no picture (a GPU?):\n{log}");
        return None;
    };
    let mut reader = png::Decoder::new(std::io::BufReader::new(file)).read_info().unwrap();
    let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut rgba).unwrap();
    let spots = log.lines().find_map(|l| Some(serde_json::from_str(l.split("shadow spots ").nth(1)?).unwrap())).unwrap_or_else(|| panic!("{args:?}: no shadow spots:\n{log}"));
    Some((rgba, spots))
}

/// Each arena of `stages` (with `args`) shows both fighters' shadows: (stage, fighter, pixels darkened) where too few.
fn shadows_on(game: &str, root: &Path, stages: &[String], args: &[&str]) -> Vec<(String, usize, usize)> {
    let save = std::env::temp_dir().join(format!("openkumite_shadows_{game}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&save);
    std::fs::create_dir_all(&save).unwrap();
    if game == "ttt" {
        std::fs::write(save.join("openkumite_game"), "ttt").unwrap();
    }
    let mut few = Vec::new();
    for stage in stages {
        let a: Vec<&str> = ["--stage", stage.as_str()].into_iter().chain(args.iter().copied()).collect();
        let (Some((on, spots)), Some((off, _))) = (shot(root, &save, &a, true), shot(root, &save, &a, false)) else { break };
        let lum = |p: &[u8; 4]| 0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2]);
        for (k, [under, cast]) in spots.iter().enumerate() {
            // the pixels darkened within 8 % of the picture's width of the segment from `under` to `cast`
            let v = [cast[0] - under[0], cast[1] - under[1]];
            let darkened = on
                .as_chunks::<4>()
                .0
                .iter()
                .zip(off.as_chunks::<4>().0)
                .enumerate()
                .filter(|(i, (a, b))| {
                    let (x, y) = ((i % 640) as f32, (i / 640) as f32);
                    let t = (((x - under[0]) * v[0] + (y - under[1]) * v[1]) / (v[0] * v[0] + v[1] * v[1]).max(1e-6)).clamp(0.0, 1.0);
                    let near = (x - under[0] - t * v[0]).hypot(y - under[1] - t * v[1]) < 0.08 * 640.0;
                    near && lum(b) - lum(a) > 4.0
                })
                .count();
            // (P2 stands: its shadow starts at its feet; P1's in the jump only where the light carries it into the
            // picture, not past its edge)
            let shown = (0.0..640.0).contains(&cast[0]) && (0.0..480.0).contains(&cast[1]);
            if (k == 1 || shown) && darkened < DARKENED {
                few.push((stage.clone(), k + 1, darkened));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&save);
    few
}

#[test]
fn every_tekken_3_stage_shows_both_shadows() {
    let Some(root) = root() else { return };
    let stages = stage_ids(&[root.join("extras/gamedata/stages.json"), root.join("gamedata/stages.json")]);
    let few = shadows_on("t3", &root, &stages, &[PAUL, KING, &["--stages", "ps"]].concat());
    assert!(few.is_empty(), "(stage, fighter, pixels darkened): {few:?}");
}

#[test]
fn every_arcade_stage_shows_both_shadows() {
    let Some(root) = root() else { return };
    let stages: Vec<String> = arcade_stages(&root).iter().map(usize::to_string).collect();
    let few = shadows_on("arcade", &root, &stages, &[PAUL, KING, &["--stages", "arcade"]].concat());
    assert!(few.is_empty(), "(stage, fighter, pixels darkened): {few:?}");
}

#[test]
fn every_tekken_tag_arena_shows_both_shadows() {
    let Some(root) = root().filter(|r| r.join("packs/ttt/assets").is_dir()) else { return eprintln!("skipping: no Tekken Tag pack") };
    let mut stages = stage_ids(&[root.join("packs/ttt/extras/gamedata/stages.json"), root.join("packs/ttt/assets/gamedata/stages.json")]);
    // (the arcade pack's arenas among Tekken Tag's: 100 on, its hidden one 199)
    let arcade = arcade_stages(&root);
    stages.extend(arcade.iter().map(|n| (100 + n).to_string()));
    if root.join("packs/t3arcade/assets/arcade/hidden.glb").is_file() {
        stages.push("199".into());
    }
    let mut few = shadows_on("ttt", &root, &stages, &[PAUL, KING].concat());
    // (Tekken 3's Gon and Doctor B., brought in by the Tekken 3 pack, with no shadow mesh of Tekken Tag's)
    if root.join("packs/ttt/extras/characters").is_dir() {
        few.extend(shadows_on("ttt", &root, &["0".into()], &["--player", "Gon", "--opponent", "Doctor B."]));
    }
    assert!(few.is_empty(), "(arena, fighter, pixels darkened): {few:?}");
}
