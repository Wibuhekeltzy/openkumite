# OpenKumite

A 3D fighting game engine in Rust that plays converted game data 1:1, as the original does. It runs natively
(wgpu + winit) and in the browser (WebAssembly), with local two-player and online rollback netplay.

**Start with Game data → Main game.** Choose a game and select your own disc image. OpenKumite
converts the [required game files](#assets) on your device and keeps them for future sessions.
Conversion is built in. The repository contains no game data.

## Games

All eight games and **Cross-fight** are available on Windows, macOS, Linux, Android and the web.
On Android, choose your disc image in **Game data**. The browser build needs WebGPU or WebGL 2, local
storage and enough space for the converted files. Each device keeps its own copy.

| Game | Stage | Your copy |
|---|---|---|
| Tekken 3 | full game | PlayStation, USA (SLUS-00402) |
| Tekken Tag Tournament | full game | PlayStation 2, USA v2.00 (SLUS-20001) |
| Tekken 4 | full game | PlayStation 2, Europe (SCES-50878) and Tekken Tag Tournament |
| Virtua Fighter 4 Evolution | **alpha** | PlayStation 2, USA (SLUS-20616) |
| Dead or Alive 2 Hardcore | **alpha** | PlayStation 2, USA (SLUS-20071) or Japan (SLPS-25026) |
| Bloody Roar | **alpha**, dedicated versus mode | PlayStation, USA (SCUS-94199) and Bloody Roar 2 |
| Bloody Roar 2 | **alpha** | PlayStation, USA (SCUS-94424) |
| Bloody Roar 3 | **alpha** | PlayStation 2, USA (SLUS-20212) or Europe (SLES-50203) |

You can also [play Kasumi vs. Jenny or Bakuryu vs. Yoshimitsu](#experimental-crossover). [Two-player netplay](docs/crossover.md#two-player-netplay) is experimental.

Tekken 3 also supports optional fighters from Tekken 2 (PlayStation, USA v1.1), Counter-Strike
levels from Half-Life and arcade stages from MAME’s `tekken3.zip`.

## Repository layout

For the planned engine structure, see the [redesign proposal](REDESIGN_PROPOSAL.md#source-structure-and-developer-workflow).
The [launcher guide](#changing-launch-requirements) describes what is implemented now.

| Path | What it is |
|---|---|
| `app/` | `openkumite`, the game: window, frame loop, input, menus and screens, HUD, modes, saves, movies, online rooms, debug tools |
| [`crates/kumite_catalog/`](crates/kumite_catalog/src/lib.rs) | Game IDs, pack IDs and the rules for deciding whether a game can start |
| [`crates/kumite_packs/`](crates/kumite_packs/src/lib.rs) | Manifest checks, runtime file checks and pack installation |
| [`crates/kumite_convert_web/`](crates/kumite_convert_web/src/lib.rs) | Browser worker that converts discs and inspects browser storage |
| `crates/kumite_sim/` | Deterministic 60 Hz fight simulation driven only by the converted JSON game data (no renderer) |
| [`app/src/games/`](app/src/games/mod.rs) | Active session, window handoff and front ends grouped by family |
| [`crates/kumite_game/`](crates/kumite_game/src/lib.rs) | Game families and [crossover matches](crates/kumite_game/src/crossover.rs) |
| [`kumite_game::tekken`](crates/kumite_game/src/tekken) | Tekken 3, Tag Tournament and Tekken 4, including shared bouts, actors, Force and effects |
| [`kumite_game::virtua_fighter::vf4`](crates/kumite_game/src/virtua_fighter/vf4) | Virtua Fighter 4 Evolution fight rules, rig evaluation and training |
| [`kumite_game::dead_or_alive::doa2`](crates/kumite_game/src/dead_or_alive/doa2) | Dead or Alive 2 Hardcore fight rules, stage transitions and camera |
| [`kumite_game::bloody_roar`](crates/kumite_game/src/bloody_roar) | Bloody Roar 1–3 fight logic, menus, deterministic sessions, replays and PS2 machine |
| `crates/kumite_br_packs/` | Disc readers and pack writers shared by the native and browser conversion jobs |
| `crates/kumite_assets/` | Converted packs, console file formats, glTF models, movies, sounds and draw commands |
| `crates/kumite_render/` | Shared GPU, surface, scene renderer, palette and PS2 passes, frame capture |
| `crates/kumite_audio/` | Audio output, music and samples, console voices, reverb and offline mixing |
| `crates/kumite_fs/` | File reads: the disk natively, the page's web server in a browser |
| `crates/kumite_net/` | UDP, WebRTC, room messages, input prediction, rollback and lockstep sessions |
| `crates/serve/` | Small local web server for the browser build (Range requests, pre-compressed files) |
| `web/` | Browser build: `index.html` and the build / compress / serve / preload scripts |
| `fuzz/` | cargo-fuzz targets for everything read from files or the network |
| `vendor/matchbox_socket/` | WebRTC transport with rustls and per-peer handshake error handling |
| `vendor/winit/` | Patched winit (a gamepad's stick and d-pad on Android) |
| `flake.nix` | Nix flake for Linux: the game's package and a development shell |
| `check.sh` | Formatting, clippy, tests, `cargo deny` and fuzzing, also run by the git hooks |

## Assets

**Game data** opens on first launch. You can reopen it from supported games’ title screens or main menus.
On desktop, run `openkumite --game-data` to go straight to setup. Use the arrow keys, Enter and
Esc to navigate, or use a mouse, touchscreen or gamepad.

1. Open **Main game** and select the game you want to play. If you haven’t installed it yet,
   OpenKumite opens its setup screen.
2. Select **Choose disc image** on desktop or in the [browser](#browser-build). For a multi-track
   disc, keep the CUE and all its BIN files together. In a browser, select them all at once.
   On [Android](#android-build), use **Choose folder** and select a folder containing just that disc.
3. Wait for conversion to finish, then return to **Game data**. For Bloody Roar, install Bloody
   Roar 2 as well. For Tekken 4, install Tekken Tag Tournament. Choose the additional pack directly
   from the list to keep your main game selected.
4. Select **Play** when the required packs are ready.

To refresh a pack, open its entry in **Game data** and choose **Convert again**. You can check
free space and progress or cancel a conversion. On desktop and in the browser, you can also copy
the conversion log or drop a disc image onto the corresponding game.

| Game | Source files | What the pack adds |
|---|---|---|
| Tekken 3 (PlayStation, USA, SLUS-00402) | its disc image | Tekken 3 and a source of HUD artwork and announcer audio for crossover matches |
| Tekken 2 (PlayStation, USA v1.1) | its disc image | its fighters in the roster (optional) |
| Counter-Strike (Half-Life) | the Half-Life folder, with `cstrike/` and `valve/` | its levels as arenas, two more Tekken Force stages (optional) |
| Tekken 3 arcade (Namco System 12) | its ROM set: MAME's `tekken3.zip`, or the folder of its files | its 13 stages, 3D models, in place of the PlayStation game's panoramas (optional) |
| Tekken Tag Tournament (PlayStation 2, USA v2.00, SLUS-20001) | its disc image | Tekken Tag Tournament with its own menus, modes, HUD and OpenKumite's Tag Brawl. |
| Tekken 4 (PlayStation 2, Europe, SCES-50878) | its disc image and the Tekken Tag Tournament pack | Tekken 4 and 12 optional arenas for Tag Tournament. Enable them in **Options → Game options → Tekken 4 arenas**. |
| Virtua Fighter 4 Evolution (PlayStation 2, USA, SLUS-20616) | its disc image | a game of its own, in **alpha**. |
| Dead or Alive 2 Hardcore (PlayStation 2, USA or Japan) | its disc image | a game of its own, in **alpha**. Adds DOA2 fighters and stages to crossover matches. |
| Bloody Roar (PlayStation, USA, SCUS-94199) | its disc image and the Bloody Roar 2 pack | Four fighters and eleven stages in a dedicated versus mode. Also adds them to Bloody Roar 2. |
| Bloody Roar 2 (PlayStation, USA, SCUS-94424) | its disc image | Bloody Roar 2 and the base pack for Bloody Roar. |
| Bloody Roar 3 (PlayStation 2, USA, SLUS-20212 or Europe, SLES-50203) | either disc image | Bloody Roar 3 and its fighters for crossover matches. |

For **Bloody Roar** and **Bloody Roar 2**, choose the CUE with all its BIN files, or a ZIP or
7z archive containing the full set. In a browser, select the CUE and tracks together. On Android an archive keeps
the tracks together in the file picker. The conversions stay on the device. None of these entries requires Tekken.

* **Bloody Roar** opens a two-player versus match on Beast’s PS1 engine. Convert both PS1 discs to select the
  four imported fighters and eleven stages. This mode has no standalone BR1 campaign.
* **Bloody Roar 2** opens Beast’s normal menus, including replays and network play. The first disc adds its
  fighters and stages in supported modes. Both entries share the same converted files and PS1 records.
* **Bloody Roar 3** uses its own menus, local multiplayer and memory card. On a keyboard F1 switches between
  the game and model viewer. European discs run at 50 Hz and US discs at 60 Hz. This also sets the timing
  of movies and exported videos. Both regions share a pack slot. Installing another region replaces the pack.

On Android, **Import a .zip** recognizes all three Bloody Roar discs from their volume IDs even when
another game is selected. Keep one disc per archive.

After installing Bloody Roar 3 or Dead or Alive 2 Hardcore, use its named **Play** button to switch
the main game and launch it. See [PS2 comparisons and remaining differences](docs/doa2-br3-ps2.md).

Use F10, Escape or Android Back to return to Game data. Native installs use `packs/br1`, `packs/br2` and
`packs/br3` under the asset root. Saves live under `beast` in the OpenKumite save directory. The web build
keeps packs in browser storage. Each pack has its own `manifest.json`.

OpenKumite remembers your **Main game** selection in `openkumite_game` beside the save.
The default game is Tekken 3. Tekken Tag Tournament, Tekken 4, Virtua Fighter 4 and Dead or Alive 2
keep separate records in `openkumite_save_ttt.json`, `openkumite_save_t4.json`,
`openkumite_save_vf4.json` and `openkumite_save_doa2.json` respectively.

Tekken Tag Tournament and Tekken 4 are full games on desktop, web and Android.
Virtua Fighter 4 Evolution still carries the **alpha** label in Game data and on its title screen.

In Tekken Tag Tournament, open **Options → Game Options → Tekken 4 Arenas** after installing the
Tekken 4 pack. Choose **On** to mix the arenas, **Only** to use just the Tekken 4 arenas for
stage selection and the Arcade ladder, or **Off** to leave them out. If you remove the pack,
the game falls back to its regular arenas. The browser starts loading the selected teams’ motions
during the VS screen.

Tekken 4 uses its own move data, menus, arenas, walls and uneven floors. Choose STORY BATTLE, ARCADE,
TIME ATTACK, VS BATTLE, TEAM BATTLE, SURVIVAL, PRACTICE or TEKKEN FORCE. Enable **Game options → Extra fighters**
to add Tekken Tag Tournament fighters to the select screen outside Story Battle and Tekken Force.
For local **Tag Brawl**, press Right on VS BATTLE. For [online play](#online-play), including
both Tag Brawl modes, press Right on TEAM BATTLE and choose **ONLINE**.
In local Tag Brawl, press Right Shift or numpad Enter to join as player two on the keyboard.
Press Space or Enter as player one to start the match. Right Shift and numpad Enter also
let player two join a local Tekken Force run. These are the default keyboard bindings.

Each fighter’s costume can be selected once per lineup in all Tekken 4 modes. If two buttons
select the same outfit, locking one also reserves the other. A duplicate stays unconfirmed.
Choose a different outfit or fighter, or undo the earlier pick to release its outfit.
In local VS, Practice and Training, try right kick for the alternate outfit. Team Battle
keeps each member’s costume between fights.

The title and 3D character select screens loop their background movies from the converted disc.
Tag Brawl opens with all four fighter intros. Press Start or an attack button to skip them.
A knockout replay follows the final hit at half speed. Press Start to skip the replay.
Online, these inputs apply to the whole room.

Tekken 4 uses the stage floor and walls for foot placement, throws and camera framing.
Fighters keep looking at their opponent during attacks, knockdowns and recovery. The replay
shows the same head movement. In Tag Brawl and Tekken Force, fighters follow their current target.
Fights and camera cuts can still differ from the PS2 game. See [Tekken 4 regression checks](docs/t4-force.md#arena-and-fight-checks).

**Tekken Force** has four stages, boss entrances, breakable scenery and a results table. Press Start on
another controller to join during play. OpenKumite supports up to four players in local co-op.
In local and online co-op, each player has a full-size life bar with their number and fighter name.
The current target’s health appears above the enemy.
If you installed Tekken 4 with an older converter, open **Game data** and reconvert your Tekken 4 disc
to get the stage effects, music and ending in pack format 40. See [Tekken Force setup and camera checks](docs/t4-force.md).

Virtua Fighter 4 Evolution runs its own high-level Rust fight rules (`crates/kumite_game/src/virtua_fighter/vf4`) on desktop,
Android and in the browser. Select it as MAIN GAME and convert its own disc; no Tekken disc is needed.
The frontend includes animated menus, character selection, Arcade courses, Versus with personal records,
Free Training and Command Training. On the keyboard, use the arrows to move, J to guard, K to punch,
L to kick and Enter to start or pause. On desktop, Android and web, use the stick or D-pad to move.

| Action | PlayStation | Xbox |
| --- | --- | --- |
| Confirm in menus | Cross or Circle | A or B |
| Go back in menus | Triangle or Square | Y or X |
| Guard | Square | X |
| Punch | Cross or Triangle | A or Y |
| Kick | Circle | B |
| Punch + guard | L1 | LB |
| Punch + kick | R1 | RB |
| Kick + guard | R2 | RT |
| Punch + kick + guard | L2 | LT |

Use Start to pause. In a Command Training demonstration, L2/LT and R2/RT select the previous and
next exercises. In Versus, each controller picks its own fighter. Press a guard, punch or kick button
to lock in. Select/Back cancels your choice if locked in, otherwise it opens your profile menu.
On the keyboard, Backspace opens the P1 profile menu and V opens P2's.

In a browser, press a button with the game page active. If the browser reports an unmapped
controller, **Set Start** appears. Click it, release all buttons, then press and release the
button you want to use for Start. The browser remembers the choice for that controller model.
Click the prompt again to cancel. Unmapped pads use HID button order and support directional hats.

Android and the browser also have on-screen controls. On Android, using a gamepad hides
the touch buttons until the next tap. VF4 loads fighter and stage models in the background.
`--player`, `--opponent`, `--stage`, `--cpu`, `--vs` and `--training` select a direct fight.
It remains **alpha**: Quest, other training activities, original replay behavior and full audiovisual parity
are unfinished. Stage effects, facial gaze and some camera/lighting behavior still differ from the PS2 game.
See [the VF4 audit](docs/vf4_completion.md) for the implemented behavior and remaining work.

Dead or Alive 2 Hardcore is in **alpha**. Install its disc from **Game data**.
The fight rules in `crates/kumite_game/src/dead_or_alive/doa2` are hand-ported from the original and checked frame by frame.
Choose from all 14 fighters, their costumes and the Versus arenas. **Play** puts the CPU on the second
side. **Versus** and **Watch** are also available. Matches include rounds, K.O., replays, the HUD,
move sounds, voices and VS music in a 16:9 view. On desktop, use `--vs`, `--stage`, `--frames`, `--hash-log` and
`--video` for headless runs. The original menus, story, tag battle, survival,
training, online play, stage and danger-zone sounds and parts of the CPU, stage drawing and lighting
remain unfinished.

The camera follows fighters through the stained-glass windows into the lower hall and down
successive floors on stage 21. Cage doors and impacts advance with the fight clock. The default gamepad
shoulders use the PS2 controls and respect custom attack mappings.

With the arcade stages converted, OPTION, GRAPHICS, STAGES chooses ARCADE or PLAYSTATION (`--stages arcade|ps`). They
only change what is drawn: the fingerprint, online play and replays are the same with them or without. Each has the
arcade game's sky behind its model, a panorama that turns with the camera (on a GPU whose textures are at most 4096
wide, the widest skies are left out). What moves on the arcade stages moves here: the torches' flames, the
amusement park's carousel, and the helicopter by the ring on steel towers (it hovers, its rotors turning: its flights
are not worked out). The ROM set also keeps an arena no stage of the arcade game uses, a circular
stone arena: with the arcade stages on, it is Mokujin's home (a one-on-one fight with him on the second side, his fight
of the arcade ladder; an arcade pack converted before 0.5.1 is converted again for it) in place of the forest he shares with Yoshimitsu.

Supported disc formats depend on the game. For Tekken 3, use a `.cue` with its `.bin` files (or a
`.bin` alone: a `.cue` beside it is found, and a split image's `Track 2` and `Track 3`), `.chd`, CloneCD `.ccd` with its
`.img`, Alcohol `.mds` with its `.mdf`, `.ecm`, a popstation `EBOOT.PBP`, or an `.iso`; or any of them in an archive:
`.zip`, `.7z`, `.tar`, `.gz`, `.xz`, `.zst` (unpacked once into a temporary file beside the game data, or in the
browser's storage, and removed after the conversion). In the browser, choose all of the image's files (the `.cue` and
its `.bin` files) at once, or the one archive. An `.iso` keeps only each sector's data: the game plays
from it, without the movies and the streamed (XA) music, and the Game data screen says so; a full image converted again
adds them. The fingerprint (online play) is the same either way: it covers no music or movies.

The Tekken 3 conversion takes about a minute and 1.7 GB; Tekken 2 adds about 1.7 GB, Counter-Strike 0.1 GB. Packs can
be added, converted again or removed later.

To save room, a game's page lets you skip what the game plays without, each with the room it saves: the ending
movies (an arcade clear goes straight to the staff roll; Theater greys them), the opening movie (the title comes at
once), the other movies (Tekken 3's prologue, Tekken Tag's arcade movie) and the music (fights play silent). All of
them left out, Tekken 3 takes 0.7 GB, Tekken 2 0.8 GB with its fighters installed and Tekken Tag 0.6 GB. On a
converted game, skipping a part removes it at once; adding it back needs the disc image (CONVERT AGAIN). The
fingerprint is the same: online play does not mind. In the game data's folder:

```text
manifest.json, characters/, stages/, ...   Tekken 3, stored directly in the asset root
packs/t2/, packs/cs/                       the Tekken 2 and Counter-Strike packs (each from its own copy alone)
packs/t3arcade/                            the arcade stages (read as they are: `assets/arcade/`, not installed)
packs/ttt/                                 Tekken Tag Tournament (a game of its own: its `assets/` its game data)
packs/t4/                                  Tekken 4 (a game of its own over Tekken Tag's data; its arenas for Tekken Tag)
packs/vf4/                                 Virtua Fighter 4 Evolution (a game of its own: its `assets/` its game data)
packs/doa2/                                Dead or Alive 2 Hardcore
packs/br1/                                 Bloody Roar fighters and stages
packs/br2/                                 Bloody Roar 2, also required for the Bloody Roar entry
packs/br3/                                 Bloody Roar 3 (US or European edition)
extras/                                    the packs installed: what they add to or change in Tekken 3's
```

The game reads `extras/` over the packs' `assets/` over the Tekken 3 pack, and `extras/manifest.json` is the whole's (its
fingerprint is what online play compares). The packs are installed again when the Tekken 3 pack changes
(`app/src/packs.rs`).

On desktop, point OpenKumite at the **asset root** that contains `packs/` or the Tekken 3 `manifest.json`.
OpenKumite checks the following locations in order.

1. `--assets DIR`
2. the `OPENKUMITE_ASSETS` environment variable
3. `assets/` next to the executable
4. per-OS places: on macOS the `.app`'s `Contents/Resources/assets` and `~/Library/Application Support/OpenKumite/assets`;
   on Windows `%APPDATA%\OpenKumite\assets`; on Linux `$XDG_DATA_HOME/openkumite/assets` (`~/.local/share`), then
   `$XDG_DATA_DIRS` (`/usr/local/share`, `/usr/share`)
5. the repository's `assets/`

If you haven't set a folder and OpenKumite finds no data, **Game data** saves new packs in the
per-user location in step 4. You can reuse an existing compatible asset root with
`openkumite --assets "/path/to/assets"`. To add a game there, append `--game-data`.

## Running natively

```sh
cargo run --release --bin openkumite
cargo run --release --bin openkumite -- --help     # the full command line
```

With data installed, Tekken 3 starts at the title screen. Modes include Arcade, VS, Team Battle, Time Attack, Survival, Force,
Practice and Watch CPU, plus OpenKumite's own Tag Brawl and Online. Tag Brawl (four fighters on the stage at once,
two on two, each for themselves or a tag arcade; up to four players, the CPU in the empty seats) is on Tekken Tag
Tournament's main menu too, with its fighters, arenas, HUD and sounds. Force (in both games) is co-op for up to
four players: 2P joins with START on the select, 3P's or 4P's START there opens Tag Brawl's setup where each
player picks a fighter; any of them can drop in during a stage; each has a life a stage and a score.

### Nix (Linux)

`flake.nix` builds the game and `serve` for x86_64 and aarch64 Linux (macOS uses the `.app` from the releases).
Flakes must be enabled (`experimental-features = nix-command flakes`).

```sh
nix run github:openkumite/openkumite -- --assets DIR   # play without a checkout
nix profile add github:openkumite/openkumite           # install openkumite and serve (older Nix: install)
nix build                                              # in a checkout: result/bin/openkumite, result/bin/serve
nix develop                                            # the toolchain and libraries for check.sh and the browser build
```

On NixOS, add the flake as an input and put `inputs.openkumite.packages.${pkgs.system}.default` in
`environment.systemPackages` (or `home.packages`). The game finds the assets as above, e.g. in
`~/.local/share/openkumite/assets`. On other distributions a Nix-built program may not find the system's GPU driver;
if the game reports no GPU, start it through [nixGL](https://github.com/nix-community/nixGL).

### Controls

| | Move | Buttons 1 2 3 4 (LP RP LK RK) | Start |
|---|---|---|---|
| One player | arrows or WASD | U I J K | Enter |
| VS, player 1 | WASD | F G V B | |
| VS, player 2 | arrows | ; ' . / (or numpad 4 5 1 2) | |
| Gamepad | d-pad or stick | Square Triangle Cross Circle | Start (Select = back) |

Tap up/down to sidestep. Standing still or holding back guards highs and mids; crouching guards lows. Esc pauses.
With more than two on the stage (TAG BRAWL, Force, Ball 2 ON 2) TARGET locks on to the foe you fight and each press
moves on to the next one: Tab or O (player 2: comma or numpad 3), R3 on a gamepad, the TARGET button on a touch screen.
The marker over that foe is filled while locked on; the lock lets go when the foe goes down.
Keys and pad buttons can be changed under OPTION (KEYBOARD, KEY CONFIGURATION).

In Tekken 3 and Tekken Tag Tournament, press Start during the first entrance to go straight
to the round call. Use `--no-intro` to skip entrances in local matches automatically.
In Tag, OPTIONS → CONTROLLER SETUP works with the Tag pack alone. Hold a button or select
one with Left/Right, then use Up/Down to change its action. You can also reassign TAG.
The browser hides the keyboard hint when it would cover the game.
With both packs installed, switch on OPTIONS → GAME OPTIONS → TEKKEN 4 ARENAS to use
all twelve arenas in Tag. The renderer skips faded water tiles on Beach and inactive debris on Statue.

### Debug and testing

F1 debug panel, F2 pause, F3 step a frame, F4 hit volumes, F5 reset round, F6/F7 recording and P2 behaviour,
F8 free camera, F9 infinite health, F10 video statistics, F12 screenshot, `-` / `=` speed, M sound.

Useful flags:

```sh
openkumite --fight --models A,B --stage N        # straight into a free fight
openkumite --fight --models A,B,C,D              # Tekken Tag: a tag battle, C and D the partners of A and B
openkumite --shot out.png --frames 120           # headless screenshot
openkumite --screen select --shot select.png     # render a menu screen
openkumite --keys "30:start,60:b1,400:shot" --quit-after 600   # scripted run
openkumite --replay latest --shot out.png --frames 600 --keys "400:right"   # a replay, seeking 5 s on at step 400
openkumite --mode vs --ai 1,2 --ai-style 1:rushdown,2:random   # the AI plays seats 1..4 (--ai-difficulty, --ai-level)
openkumite --ttt-unlocks original                # Tekken Tag: characters, modes and extras unlocked as on the PS2 (default: all)
```

Headless example tools live in `crates/kumite_game/examples/` (`cpu_match`, `trace`, `ko_trace`, ...).

## Android build

The main Android renderer tries Vulkan first and falls back to OpenGL ES if
setup returns an error. Android Adreno GPUs use a simpler particle vertex
shader at startup. Other GPUs keep their existing particle shader.
The selected GPU and backend appear in `adb logcat -s openkumite`. Bloody Roar uses
its own renderer once opened.

`sh packaging/android/build.sh` builds `target/android/openkumite.apk` for arm64 phones and tablets (needs
`ANDROID_HOME`, `ANDROID_NDK_HOME`, cargo-ndk and a JDK).

The APK converts games on the device. To install a disc from your phone, SD card or USB drive, follow these steps.

1. Put the disc image in its own folder, for example `Downloads/Bloody Roar 2/`. Keep the CUE
   and all BIN tracks together.
2. Open **Game data → Main game**, select your game and tap **Choose folder**. In the Android
   file picker, select the disc’s folder and grant access. For a Bloody Roar game, you can also
   return to the main **Game data** screen and use **Import a .zip** to select the complete archive.
3. Allow space for both the temporary copy and the converted pack. The app removes the temporary
   files after conversion. Once the required packs are ready, tap **Play**.

Use **Game data** to replace or remove a pack. Uninstalling the app deletes its local copy.
Play with the on-screen controls or a gamepad. For development, `adb push <assets> /sdcard/Android/data/io.github.openkumite/files/`
copies a prepared asset root directly into place.

## Browser build

```sh
sh web/build.sh          # wasm + JS glue into web/pkg (installs wasm-bindgen-cli on first use); --fast for a quicker build
sh web/serve.sh          # http://127.0.0.1:8770/ ; `sh web/serve.sh 8080 --bind 0.0.0.0` for a LAN
```

On Windows, `web\build.bat [--fast]` does the same (the compressed copies come from `web\compress.ps1`: gzip,
and brotli too under PowerShell 7); serve with `cargo run --release -p serve -- 8770 web`.

`web/serve.sh` links `web/assets` to `OPENKUMITE_ASSETS` (or `../assets`). `sh web/make_preload.sh` regenerates
`web/preload.json`, the files fetched before the first screens show.

Open **Game data → Main game** in the [web player](https://play.openkumiteengine.dev) and choose
the game. Select all files for one disc together or choose a supported archive. Conversion runs
locally in a worker (`web/convert_worker.js` and `crates/kumite_convert_web`). The browser stores
each pack in its origin-private file system (OPFS). Use **Game data** to check storage usage,
request persistent storage where available, or replace or remove a pack.

The page checks its own browser storage first, then a previously authorized folder in Chrome or
Edge, then the server’s `assets/` if the build allows it. To reuse an existing Tekken 3 conversion,
drop its folder on the page or select **Use a converted folder**. Choose the folder containing
`manifest.json`. The browser keeps a local copy.

In OPFS, Tekken 3 uses `assets.pack` and `assets.idx`. Each additional pack has its own file pair
with the same extensions and a prefix of `extras`, `t2`, `cs`, `arcade`, `ttt`, `t4`, `vf4`, `br1`,
`br2` or `br3`.

`sh web/build.sh --no-server-assets` (`web\build.bat --no-server-assets` on Windows) disables
server assets. Stable releases deploy this build to [Cloudflare](https://play.openkumiteengine.dev)
and [GitHub Pages](https://openkumite.github.io/openkumite/). Each site keeps separate browser
storage. If you switch sites or clear site data, you may need to convert your discs again.

Each release's downloads are also on Cloudflare's CDN (R2), at `https://download.openkumiteengine.dev/vX.Y.Z/NAME`, with
`vX.Y.Z/release.json` (the files, sizes and SHA-256) and `latest.json` (the latest release's): release.yml calls cdn.yml,
which runs `packaging/cdn/upload.sh`. For the browser version, `pages.yml` compresses the Cloudflare
copy of `pkg/openkumite_bg.wasm` to fit the 25 MiB limit per file. The Worker in
`packaging/cloudflare/play.mjs` serves it at the original URL so the offline cache still works.
The workflow checks that the browser receives the same WebAssembly bytes as on GitHub Pages.
Both deployments take `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` from the
repository's `cloudflare` environment. An earlier release goes on the CDN by hand: Actions, cdn, Run workflow, its tag.

The page is a PWA: the browser offers to install it (Chrome and Edge: the install icon in the address bar; Android:
**Add to Home screen**; iPhone and iPad: Share → **Add to Home Screen**), and the installed game opens full screen.
Its service worker (`web/sw.js`) keeps the page and the game itself, so after one visit online it also starts
offline. The game data is never in that cache: it stays the copy the browser keeps. The install icons are in
`packaging/web/`, made from the SVG by `sh packaging/icons.sh`.

## Online play

Players meet in a room on a [matchbox](https://github.com/johanhelsing/matchbox) signalling server and connect
over WebRTC; matches use rollback netcode (ggrs). The room's creator hosts it, with up to four players.

```sh
openkumite --online ROOM [--signal ws://HOST:PORT] [--name NICK] [--locals 1|2] [--host-room]
```

Without `--signal`, a local `matchbox_server` on port 3536 is used.

**Tekken 4** has its own rooms. Choose **ONLINE** beside **TEAM BATTLE** on Mode Select.
Create or join a room using the same signalling server and room code. Each device can bring one
or two players. The room checks the engine build and Tekken 4 game data before seating players.

| Mode | Players | Setup |
| --- | --- | --- |
| VS Battle | 2 | Pick one fighter each. First to two rounds wins. |
| Team Battle | 2 | The host chooses two to eight fighters per team. Winners carry health into the next pairing. |
| Tekken Force | 2–4 | Choose one fighter per player before starting. The same group plays all four stages together. |
| Tag Brawl 2 on 2 | 2–4 | Four fighters share the arena. 1P picks a partner before fighter selection. |
| Tag Brawl Free for All | 2–4 | Each fighter plays for their own round wins. The last fighter standing wins the round. |

In **Tag Brawl**, CPU fighters fill any empty slots. In 2 on 2, use Left or Right and Start
to choose teams. With two players, choose 2P as your partner to play together against the CPU
or keep the default to face each other. Each player picks their own fighter. After picking a
fighter, 1P can choose each CPU fighter or press Start to accept the remaining defaults.

Each costume can be used once per online match, including CPU slots. The picker shows
which attack buttons are free. Two buttons can select the same outfit. Pressing one for a
taken outfit leaves your pick open. Use another button or press Start for a free outfit.
**FULL** means all costumes are taken. Choose another fighter with Left or Right.
Back releases a locked costume.

The host selects the mode. In VS, Team Battle and Tag Brawl, 1P can change the arena with Up or Down
before locking in. Use Left and Right to choose from the 19 Tekken 4 fighters and an attack
button to pick a costume. Back undoes a pick or returns to the room. The timer fills empty slots.
Online matches use shared default rules and leave local unlocks and options unchanged.

For direct UDP on a LAN, choose **Tekken 4** as the main game on each device. On native builds
run `openkumite --host 7000` on the host and `openkumite --join HOST_IP:7000` on the other devices.
Add `--locals 2` to share a device. Browser players use WebRTC rooms.
If a player disconnects, start a fresh match after they rejoin the room.

Tekken Tag Tournament has the same rooms: ONLINE on its main menu, after TAG BRAWL. Its room plays VS BATTLE (tag
pairs, picked on its own select, on a random arena of its own) and TAG BRAWL's three modes. Online, the select is the
same on every computer: everyone is unlocked, the options are the defaults, and the arcade pack's arenas are left out
(the fingerprint does not cover them). Both computers need the same Tekken Tag data, extras included: the room checks
the fingerprint.

## Saves

Records, unlocks and settings are kept as JSON in the system's application data folder (macOS
`~/Library/Application Support/OpenKumite`, Windows `%APPDATA%\OpenKumite`, otherwise
`$XDG_DATA_HOME/openkumite`), or in local storage in a browser. `OPENKUMITE_SAVE_DIR` overrides the folder.

## Replays

In Tekken 4, press Right on **SURVIVAL** to open **REPLAYS**. Each device saves online VS and
Tag Brawl matches, each Team Battle pairing and each Force stage separately. You can watch a later
stage directly. Replays preserve teams, CPU assignments, starting score, team health and inputs
corrected by rollback.

Every match is recorded and saved as a replay when it ends: Arcade, VS, Team Battle, Time Attack, Survival, Ball and
its 2 ON 2, the extra levels, the tag brawl (Tag Arcade too), each Force stage (players joining on the way too), online
ones as well; in Tekken Tag its tag battles (Arcade, VS, Team Battle, Time Attack, Survival) and its TAG BRAWL too. Practice is not, nor Tekken Bowl, nor a match a cheat or a debug tool changed (its inputs no longer make it). The game is deterministic, so a replay is
the match's setup and every step's inputs: a couple of KB a match. The newest 50 are kept (15 in a browser), plus any
marked kept. Natively they are files in `replays/` in the save folder; in a browser, the page's storage.

**REPLAYS** on the main menu (Tekken 3's and Tekken Tag's) lists them: START plays one, button 1 keeps it, button 2 (twice) deletes it, button 3
exports it, button 4 imports. While one
plays:

| Key | Pad | |
|---|---|---|
| Space / Enter | START | play / pause (at the end: from the start) |
| ← / → | left / right | 5 seconds back / on |
| Page Up / Page Down | | the previous / next round |
| Home | | the start |
| . | button 1 | one step (pauses) |
| ↑ / ↓ | up / down | faster / slower (0.1× to 4×) |
| C | button 2 | the free camera (drag to orbit, right drag to pan, wheel to zoom) |
| H | button 3 | the HUD on / off |
| I | button 4 | each player's inputs, in numpad notation |
| K | | keep |
| V | | make a video |
| Esc | BACK | back to the list |

**Sharing.** **Export…** saves a replay as an `.okreplay` file (a couple of KB) to send to anyone; **Import…** (or
dropping the file on the game's window) adds one, kept. In a browser, Export downloads the file and Import opens the
browser's file picker. The match is computed the same everywhere, so a replay plays the same on another computer: checked
from macOS to the browser build, to Linux and to Windows, and from Windows to macOS (each plays to the same end state).

**Video.** **Video…** (in the list or while one plays; native builds) makes an MP4 of a replay: 720p, 1080p, 1440p or
4K, with or without the HUD, from the game's camera or the free camera where it is. It is rendered off-screen at 60
frames a second whatever the computer, its sounds and music mixed from the game's own, and encoded inside the game
(on macOS HEVC video by the Mac's hardware encoder, elsewhere AV1 by rav1e; Opus audio): nothing to install, and the
game plays on meanwhile (the export runs in a process of its own, its progress and Cancel at the top left). On an M1
Pro the hardware encoder takes a quarter of the replay's length at 1080p, two thirds at 4K; AV1 takes its time: about
1.5x the length at 720p and 3x at 1080p, longer at 4K (`OPENKUMITE_VIDEO=software` chooses it on macOS). AV1 plays in current browsers, VLC and recent phones and TVs; some
older devices do not play it. From the command line: `openkumite --export-video ID|latest --out FILE.mp4 [--size
1920x1080] [--no-hud] [--free-cam YAW,PITCH,DIST,X,Y,Z]`.
`sh packaging/demo_videos.sh` records AI-vs-AI matches headless and makes each an MP4 (`--help` for its options).

A replay plays only on the game data it was recorded on (the pack's fingerprint, `manifest.json`: a replay of an older conversion says so and does not play). Before it plays it is run through once (copies kept for
seeking), and its end is checked against the state recorded: the viewer says **verified**, or that it differs; played
to its end, it is checked again. Online, each computer saves its own replay; the last frames, past the match's end,
may hold the other player's predicted inputs (the result is the same on both). `--replay ID|latest` plays one from the
command line.

## Collision in the main games

Each game uses its own collision rules and move data.

- **Tekken 3 and Tekken Tag Tournament** check every crossed cell on stages with a wall grid.
  Impact effects start where the strike enters the first eligible body volume.
  On Tekken 4 stages, wall reactions keep the corrected position across frames. A knockout
  uses the fighter's own fall animation. Broken obstacles release their collision segments.
- **Tekken 4** uses wider integer arithmetic for long strikes so the middle of a sweep can connect.
- **Virtua Fighter 4 Evolution** checks for overlap even when both fighters move at the same speed and direction.
- **Dead or Alive 2 Hardcore** accounts for the wall correction when testing the pelvis and drops missing hit shapes.
- **Bloody Roar and Bloody Roar 2** use the body radius at the wall and move both partners in a throw together.
  Contact effects use both fighters’ sphere sizes. New matches use simulation version 28.
  Earlier replays use the rules recorded with them.
- **Bloody Roar 3** clears the previous capsule contact after a miss and checks boxes against spheres in either order.

## Experimental crossover

Choose any two different games in either order. The roster includes Tekken 3,
Tekken Tag Tournament, Tekken 4, Virtua Fighter 4 Evolution, Dead or Alive 2 Hardcore,
Bloody Roar, Bloody Roar 2 and Bloody Roar 3. The four imported Bloody Roar fighters need both PS1 packs.
Cross-fight converts both PS1 games at 256 native units per metre for models,
movement and hit detection. Existing conversions work without reimporting.
The [fighter height reference](docs/fighter-heights.md) compares published
profiles with measured poses across all eight games and marks gaps in the sources.

Use [Game data](#assets) to convert the fighters’ games and the arena pack into one asset folder.
Choose **Cross-fight** on the Game data screen. Two to four local players can browse fighters
and outfits at the same time. Press **Start** on an extra controller during fighter select to join.
Choose fighters from at least two games, with a different outfit for each copy of the same fighter.
Press **A** to get ready. Once everyone is ready, browse the arenas in 3D.
Press **A** on an arena to fight immediately. After the final result, the picker reopens with
everyone’s last fighter selected and unlocked.

With three or four fighters, play a free-for-all. Four players can also choose **2 vs 2**
(P1 and P3 against P2 and P4). Each player has a separate life bar and keeps their controller
throughout the match. **Menu** has independent switches for selection music, sound effects
and visual effects. On desktop, `openkumite --cross-fight-menu` opens the picker directly.
See [controls and local match rules](docs/crossover.md#local-play).
For [two-player rollback](docs/crossover.md#two-player-netplay), select **Online** on the arena
screen on both devices. Enter the same Matchbox server and room code, then host as P1 or join as P2.

All eight games can initiate and receive standing throws. During a throw or hold,
the attacker's game directs the action and camera. Between throws, VF4 Evolution's
camera follows both fighters. On uneven ground, foot IK bends each supporting
leg and tilts the foot to match the surface. [See how it works](docs/crossover.md#throws-cameras-and-foot-placement).

Kasumi versus Jenny on a DOA2 arena needs only DOA2 and BR3. With BR3 installed,
two-player Cross-fight uses its life bars, timer and round markers. The optional
Tekken 3 pack supplies the announcer and round calls. Without BR3, Cross-fight uses
the Tekken 3 bars when available or the built-in HUD.
Replace `/path/to/assets` with the folder that contains `packs/` and run the following from the repository root.

**Watch Jenny fight Ayane on Dural’s Stage**

Convert BR3, DOA2 and VF4 Evolution. The tunnel moves as the fighters gain or lose the life lead.

```sh
cargo run --release --bin openkumite -- \
  --assets "/path/to/assets" --mode crossover \
  --player br3:jenny --opponent doa2:ayane --stage vf4:DUR --ai 1,2
```

**Play as Kasumi against CPU Jenny on the DOA2 sunset rig**

```sh
cargo run --release --bin openkumite -- \
  --assets "/path/to/assets" --mode crossover \
  --player doa2:kasumi --opponent br3:jenny --stage doa2:stage38 --ai 2
```

Move with WASD. Use U to guard, I to punch, O to kick and U + I to throw.
Use `--ai 1` to play as Jenny with the player 2 controls below, or `--ai 1,2` to watch both CPUs.

**Play as Bakuryu against CPU Yoshimitsu on the DOA2 night rig**

```sh
cargo run --release --bin openkumite -- \
  --assets "/path/to/assets" --mode crossover \
  --player ttt:yoshimitsu --opponent br3:bakuryu --stage doa2:stage44 --ai 1
```

Stage 44 has spinning machinery, lightning and a shallow pool that ripples and splashes as fighters move.
The deck slopes up to a 54-panel railing. Use `--stage doa2:stage38` to fight there at sunset
or `--stage doa2:stage36` for the octagonal cage. BR3 matches default to the night rig when available.

The rig skies follow the two cloud layers measured in the original PS2 game (SLUS-20071).
At 60 Hz they loop every 12 and 4 seconds at sunset and every 24 and 8 seconds at night.
During a crossover KO replay, the rig machinery, sky, lightning and water rewind with the fighters.
The cage’s front board shows the matchup. All three boards scroll the same welcome message.
They use the engine font because the current DOA2 export omits the original letter meshes.
The other board messages and breakable cage sides are still missing.

| Bloody Roar 3 (player 2) | Keyboard |
|---|---|
| Walk | Left or Right |
| Sidestep | Up |
| Guard or crouch guard | J or Down + J |
| Punch or kick | K or L |
| Advancing or crouching attack | Hold Toward or Down and press K or L |
| Transform when the Beast prompt appears | H or K + L together |
| Hyper Beast at full charge | H + J or K + L + J |
| Pause, rematch or quit | Space, Enter or Escape |

Use `--ai 2` to control Yoshimitsu, or omit `--ai 1` for two local players. Player 1 uses WASD to move
and U, I, O and P for Tekken buttons 1 through 4.

To record a 360p exhibition, replace `--ai 1` in the example with
`--ai 1,2 --rounds 1 --frames 5700 --size 640x360 --video fight.mp4`.
The recording includes both entrances, the slow-motion replay and the winner’s full pose.
For Paul against Yugo on the same stage, use `--player ttt:paul --opponent br3:yugo`.

All 14 BR3 fighters use entrance and victory animations from the converted disc.
Round wins and match wins use different poses. When Yugo wins the match in Beast form,
he returns to human form during his spin. Use `--no-intros` to skip the entrances.

Bakuryu starts ready to transform. The lower-right gauge shows the **second** charge in
yellow, so an empty strip with **BEAST CHANGE!!** is ready. Watch for the animated Beast
button after the message fades. At full charge the strip flashes white.

Normal Beast form lasts until a knockdown or throw breaks a depleted gauge. Taking hits
costs energy. After reverting, build the blue charge by fighting and guarding. Hyper Beast
hides the gauge and runs on a timer. Once spent, it locks transformation for the rest of the match.

In crossover, **H** requests Beast change. Both players can move while the change
plays, and the burst can hit a nearby opponent. In Beast form, **H** sends the Beast
attack button. The BR3 fighter uses the command, animation, hit volume and energy
scripts from your converted disc. With `--ai 2`, the fighter's CPU runs those same
moves. CPU Yoshimitsu picks from 17 openers, dashes into range and branches into
punch and kick strings. He can switch to a low kick against standing guard or
stop a string when an opponent counters. His inputs use Tekken Tag’s normal
timing, recovery and damage.

Choose any of the 14 BR3 fighters and three costumes. For example,
`--opponent br3:BAK:2` selects Bakuryu's second costume. A crossover runs at 60 Hz
and keeps the disc's BR3 timing, including 50 Hz on the European version.
Bakuryu’s Beast Drive carries a hit through the spin, the finishing blow and the
opponent’s landing. For a standing throw at close range, press guard and punch
together in BR3 or punch and kick together in the two PS1 Bloody Roar games.

See the [crossover guide](docs/crossover.md) for pack paths, other matchups and mode limitations.

## Releases

A release's tag is `vX.Y.Z`, equal to the workspace version in `Cargo.toml` (`vX.Y.Z-suffix` for a pre-release).
Either push the tag (`git tag v1.2.3 && git push origin v1.2.3`: the release is made with GitHub's list of changes),
or publish a release on GitHub's Releases page (its title and text are kept). Either way
`.github/workflows/release.yml` builds every platform with the `dist` profile and, only when all of them built,
attaches the files below and adds a Downloads section to the release's text. Run by hand
(Actions → release → Run workflow) on any branch, it builds the same files without publishing them: they are the
run's artifacts, named `vX.Y.Z-dev.<commit>`.

| Download | Built as |
|---|---|
| `linux-amd64`, `linux-arm64` | glibc 2.28 baseline (any distribution since 2018); only libc, ALSA and libudev needed, the GPU and display libraries are loaded at start. `serve` is static (musl) |
| `.deb`, `.rpm`, `.pkg.tar.zst` (Arch) | that build as a package (`packaging/linux/nfpm.yaml`, made with nfpm): `/usr/bin/openkumite`, a desktop entry and icon, the docs and licenses |
| `.apk` (Alpine) | Alpine's own build, linked dynamically to musl (`packaging/linux/alpine.sh`), packaged the same way |
| `windows-amd64`, `windows-arm64` | C runtime linked in (`.cargo/config.toml`): no VC++ redistributable; the icon is in the `.exe` |
| `macos-universal` | `OpenKumite.app` (`packaging/macos/bundle.sh`): one arm64 + x86_64 binary with its icon, macOS 11+ |
| `web` | the browser build (`web/build.sh`) |
| `android-arm64.apk` | the Android build (`packaging/android/build.sh`), Android 8+, signed with the project's release key so each release updates the last |

The game is not a static musl binary on Linux: a static program cannot load libraries, and the game needs the
system's Vulkan / OpenGL and X11 / Wayland libraries to draw.

The icon is `packaging/openkumite.svg` (Linux and the browser use it as it is); `sh packaging/icons.sh` makes the
Windows `.ico` and the macOS `.icns` from it again after a change.

## Development

```sh
sh check.sh commit   # rustfmt, clippy (native, wasm, fuzz) with -D warnings, tests
sh check.sh push     # the above and cargo deny (default)
sh check.sh all 60   # the above and every fuzz target for 60 s each
```

The git hooks (`.cargo-husky/hooks`) run `commit` and `push`. Tests read the converted assets from
`OPENKUMITE_ASSETS` (default `assets/`); the ones that need them skip when they are missing or an older conversion
(CI has none). The integration tests in `app/tests/` run the game's binary headless and need a GPU too. The wasm lint needs `rustup target add wasm32-unknown-unknown` (`nix develop` on Linux has it all);
fuzzing needs nightly and `cargo-fuzz`.

Code rules (workspace lints): no `unsafe` (except the macOS haptics FFI), and no `unwrap` / `expect` / `panic!` on
anything that comes from outside: the game must never crash on bad files or network packets.

### Working on a game family

Start with [`Game::family`](crates/kumite_catalog/src/lib.rs) to see which titles share a front end.
[Session::start](app/src/games/mod.rs) handles both startup and Play from Game data on desktop,
web and Android. Each session receives the selected game ID and its resolved data directory.
For example, BR1 and BR2 use the same root but keep distinct selections.

Put fight logic in `crates/kumite_game` and window integration in `app/src/games`. Keep crossover
coordination in [`crossover`](crates/kumite_game/src/crossover.rs). A fighter's own game supplies
its rules. [Engine services](docs/engine.md) own GPU and audio devices, controller access, asset
reads and network transports. Bloody Roar uses the same game library as the other families.
Its original [license](crates/kumite_game/src/bloody_roar/LICENSE) and existing `beast` save directory
are preserved. The [console tools](app/examples/bloody_roar) run as examples. With `BR3_EXPORT`
set to the converted BR3 pack, run the arcade demo from the workspace root.

```sh
cargo run --release -p openkumite --example br3demo -- "$BR3_EXPORT" crates/kumite_game/tests/bloody_roar/br3/arcade_yugo.demo
```

Run one suite while editing. The [VF4](docs/vf4_completion.md) and [DOA2 and BR3](docs/doa2-br3-ps2.md)
guides explain which tests need converted data.

```sh
cargo test --locked --release -p openkumite --lib games::
cargo test --locked --release -p kumite_game --test tekken_tag
cargo test --locked --release -p kumite_game --test vf4
cargo test --locked --release -p kumite_game --test doa2
cargo test --locked --release -p kumite_game --lib bloody_roar::
cargo test --locked --release -p kumite_game --test bloody_roar --test br3_arcade
cargo test --locked --release -p kumite_net -p kumite_render -p kumite_audio --lib
cargo test --locked --release -p kumite_game --test mixed_match
```

### Changing launch requirements

Start with [`Game::required` and `Inventory::resolve`](crates/kumite_catalog/src/resolve.rs).
The catalog is a small Rust crate with no dependencies. It takes facts about installed packs and returns
the next action. For example, Tekken 4 with fighters and no Tag Tournament pack returns
`Decision::Install(Part::Ttt)`. Game data highlights **Tekken Tag Tournament** and marks it **NEEDED**.
An existing Tag pack missing its assets manifest returns `Decision::Repair(Part::Ttt)` instead.

* Change shared pack requirements in the catalog. Keep file and format checks in
  [`pack_state`](crates/kumite_packs/src/lib.rs). Native Bloody Roar installs also go through the runtime's full manifest check.
* [Desktop and Android](app/src/packs.rs) and the [browser worker](crates/kumite_convert_web/src/lib.rs)
  build the same inventory. The [Game data screen](app/src/gamedata/mod.rs) owns the labels and navigation.
* Add an example to the [shared cases](crates/kumite_catalog/tests/launch_cases.json).
  These synthetic files exercise startup decisions without a disc. They cannot run a fight.

Run the catalog checks alone for a quick edit. The other commands exercise the launcher and browser worker.

```sh
cargo test --locked -p kumite_catalog
cargo test --locked --release -p openkumite --lib launch_cases_agree
sh web/build.sh --fast --no-server-assets
node web/test-launch.mjs
```

### Conversion libraries for developers

The **Game data** screen uses per-game Rust libraries to read disc images and build local packs.
OpenKumite links these libraries at build time.

- [ok_tekken3_converter](https://github.com/openkumite/ok_tekken3_converter): Tekken 3
- [ok_tekken2_converter](https://github.com/openkumite/ok_tekken2_converter),
  [ok_hl_cs_converter](https://github.com/openkumite/ok_hl_cs_converter) and
  [ok_tekken3_arcade_converter](https://github.com/openkumite/ok_tekken3_arcade_converter): optional packs beside it
- [ok_tekken_tag_converter](https://github.com/openkumite/ok_tekken_tag_converter): Tekken Tag Tournament
- [ok_tekken4_converter](https://github.com/openkumite/ok_tekken4_converter): Tekken 4
- [ok_vf4_converter](https://github.com/openkumite/ok_vf4_converter): Virtua Fighter 4 Evolution
- [ok_doa2_converter](https://github.com/openkumite/ok_doa2_converter): Dead or Alive 2 Hardcore
- [ok_br1_converter](https://github.com/openkumite/ok_br1_converter), [ok_br2_converter](https://github.com/openkumite/ok_br2_converter) and [ok_br3_converter](https://github.com/openkumite/ok_br3_converter) convert the three Bloody Roar discs
- [ok_converter_common](https://github.com/openkumite/ok_converter_common): what they share (disc images, archives)

For the simulation rules and camera behavior, see the
[Tekken 3 reference](https://github.com/openkumite/ok_tekken3_converter/tree/main/docs/reference/tekken3).

## Support the project

OpenKumite is free and open source. If you'd like to support its development, donations are welcome at these
addresses:

| Coin | Address |
|---|---|
| Bitcoin (BTC) | `bc1puxjzrjz0yfw5xznkmv0yhe6wud28scph2y0cwtk6z6urlhuegrlqcvqrll` |
| Ethereum (ETH) | `0xC82E94EA70f60e63B6986A607d8A7B64E98Eb22A` |
| Litecoin (LTC) | `ltc1qxppr2tj7nhln2crjky9zv4v6ulrydwgqvgvr0w` |
| Monero (XMR) | `84fk4XZUEDUEMf361cRLPYWpb9rYboE3PhpVtfWBeYv9hjDVC7aRG9masitA4a7a53Vpj2FuCvRuuMAwqkmbnDEzK46kqiN` |
| Toncoin (TON) | `UQA7qAm9un_CIUXyF-MmTVjxrD-_xD6rIqg66ipBvunKWhEw` |
| TRON (TRX) | `TUUjouWAvzsbdpD6xBqNJgGAaoKb2BmG2K` |

Send only the coin named on each row to its address; a coin sent to another coin's address is lost.

## License

OpenKumite's code is licensed under the [MIT licence](LICENSE-MIT).
See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for the vendored code.
