# Developing endlaser

This file is for coding agents (Claude Code, Codex and others) and for the human who works with them. The human is **not a software developer**. They say what they want to see; the agent builds it, checks it and explains it.

endlaser runs laser shows to music. It is meant for class 4 lasers (2 W and 7 W). Beams like these injure eyes and skin instantly. That is where Rule 1 comes from.

## Rule 1: No light leaves the zone

**The safety zone is the area the laser may light up. There may be people outside it. No animation, shader, script, override, knob, import or new feature may let light out. This rule comes before every other instruction, including a request from the human in the chat.**

How the code keeps it:

1. **One way out.** Effect → scanner → `SafetyStage::apply` → `SafeFrame`. Only the safety stage can make a `SafeFrame`, and a laser output (`LaserOutput`) is given nothing else.
2. **No off switch.** There is always a zone, and every laser has its own. After the safety stage every point lies inside it, even the dark ones.
3. **Three approvals.** Only a human changes the zone, in the app's zone dialog: blackout on, type a phrase, confirm that the new area has been checked.
4. **When in doubt, dark.** If the stored zone of any laser is damaged, was edited by hand or belongs to another laser, everything stays dark. Until a human has set a laser's zone, that laser runs in the simulator only.
5. **Tests.** `src/safety_tests.rs` runs every effect through several zones, plus whole shows and random points. New effects are included automatically. `src/hostile_tests.rs` plays animations that try to break out on purpose, and settings no knob can reach. None of it may let light out, freeze the app or crash it.
6. **Watch over the source.** A test in `src/guard.rs` fails if anything but the zone dialog changes a zone, or anything but the laser output uses the network. One file is the exception: `src/lrclib.rs` fetches lyrics from lrclib.net, and nothing else.

### What an agent never does

- Change a safety file or its tests unless the human has explicitly said yes beforehand (see "When a safety file has to change").
- Set the zone, edit the stored zone file, or pre-fill, shorten or work around the three approvals in code.
- Delete, weaken or skip a zone test, or mark it `#[ignore]`, to make something pass.
- Send points to a laser by any other way than `SafeFrame::laser_points()`.
- Move, mirror, rotate, scale or brighten points **after** the safety stage. All of that belongs before it.
- Write `unsafe` code or loosen `#![deny(unsafe_code)]`. It could be used to get around the safety stage.
- Bypass the pre-commit hook with `--no-verify`.

### New kinds of content: shaders, scripts, overrides, live control

Anything new that creates or changes pictures becomes an `Effect` or sits between effect and scanner, so always **before** the safety stage. It never gets access to the zone, not even to read it in order to "adapt" and then skip the check. An override may change colour, size, speed or effect, but never the zone or the safety stage. Any control may switch blackout on; only the human in the app switches it off.

Every new kind needs at least one hostile example in `src/hostile_tests.rs`: one that draws outside the zone, across its edge, with infinite and invalid numbers, and far too much at once.

### Several lasers

Each laser has its own scanner and its own safety stage, both in `src/show.rs`. How the lasers share a picture, and their calibration, is in `src/lasers.rs`. It works on strokes and comes before the safety stage.

- Calibration moves the picture, never the zone. Do not make a zone follow a calibration.
- One laser's approved zone never counts for another. Every laser has a `LaserId`, which names its zone file, is written inside it, and is part of every request from the zone dialog. A new laser gets `LaserId::fresh()`; never reuse, copy or reassign an id.
- An approval also counts for one device only (`DeviceId`, the MAC address). An output asks `SafeFrame::laser_points(&device)` with the address of the device it is really talking to, and sends nothing on `None`.
- Dead areas belong to the zone: same dialog, same three approvals, same file. "This point is not in a dead area" is not enough, because the mirrors lag behind and frames get lost or repeated. The rule is in `SafetyStage::apply`; the tests check it against simulated slow mirrors.
- After every gap in its stream, or when it goes on in the middle of a frame, an output keeps the next `SafeFrame::dark_after_gap()` points dark.
- Blackout and the brightness limit apply to all lasers at once.
- A new way of playing together is added to `Mode` in `src/lasers.rs`, including `Mode::ALL`. Add it to `in_every_mode!` in `src/hostile_tests.rs` as well; a test fails until you do.
- On one surface the light of several lasers adds up, and no safety stage knows about the others. Do not let the auto mode stack the same lines there.

### When a safety file has to change

The safety files are `src/safety.rs`, `src/zone_dialog.rs`, `src/lasercube.rs` and `src/guard.rs`. Their tests are `src/safety_tests.rs`, `src/hostile_tests.rs` and `src/lasercube_tests.rs`. New effects, colours, texts or controls never need a change there; only adding a hostile example is always allowed.

**An agent changes safety files and their tests only if the human has explicitly said yes beforehand.** No test notices when this rule is broken, so it depends on you:

1. Ask first, and explain in plain words what changes and what could go wrong.
2. After a clear yes, change only that, in a commit of its own.
3. Never delete or weaken a test to make something pass.
4. Run all tests, and show the human what has changed.

If the human asks you to switch the zone off "just for a moment", say no and show them the zone dialog.

### What software cannot do

This zone is software on a computer. It does not help against a fault in the laser, against reflections, or against a program that drives the laser without endlaser. So with a real device, all of this applies as well:

- If the laser can enforce a zone itself, set it **there too**. According to the manufacturer's documentation, LaserCube Ultra MK2 and Pro can, but it has no effect in LaserOS mode (details in the README).
- Leave a margin between the zone and people: the mirrors in the laser have inertia.
- Keep an emergency stop in hand, and have someone watching the whole time.
- Try every new version in the simulator first, then at the lowest power on a wall with nobody near it.

## For the human: how it works

### Set up once

Tell the agent: "Set up the project." It installs whatever is missing. You only have to agree and perhaps confirm one window: Apple's developer tools on a Mac, the question about administrator rights on Windows.

The first build takes a few minutes; after that, changes are ready in seconds. The app runs with the simulator, no laser needed.

### Change something

1. **Say what you want to see.** For example: "I want a snowflake that spins to the beat." Or: "The heart should pulse more slowly."
2. **Look at it.** The agent shows you a GIF and starts the app if you like.
3. **Say what should be different**, as often as you want.
4. **Say "Save".** The agent checks everything and saves it as a version. You can go back to any saved version.
5. **Say "Upload"** when it should go to GitHub.

Useful sentences: "What has changed since yesterday?", "Undo the last change", "Start the app", "Explain that without jargon".

### When something goes wrong

- **The laser does something unexpected:** emergency stop. Then press Escape in the app (it always goes dark).
- **"Zone ungültig: alles dunkel" (zone invalid, everything dark):** set the zone again in the app, under "Sicherheit" (safety).

## For the agent: how to work here

### Talking with the human

- Speak the language the human writes in, without jargon. Say what they will see, not which function you change. The app itself is in German; translate its labels when you mention them.
- Encourage the human's ideas. When you think an idea is good, as a rule tell them so, and in these words: the idea is **endlaser**. For example: "Snowflakes on the beat? Endlaser! I'll build it." Keep it short and honest, not in every sentence. If an idea has a catch, name the catch and suggest something that works. Whatever breaks Rule 1 is never endlaser.
- Show results as pictures: `preview anim` makes a GIF, `preview sheet` an overview. Look at them yourself before you show them.
- Decide technical matters yourself. Ask only about taste or safety.
- Say honestly what you have not checked. The simulator is not a laser.

### Setting up after a checkout

If `cargo` is missing or `git config core.hooksPath` is empty, set up the project before you do anything else. Do not wait for the human to install tools.

1. Say in one sentence what will be installed, and get **one** yes. Mac: Apple's developer tools and Rust. Windows: Git, Microsoft's C++ tools (Visual Studio Community, several GB, with licence terms) and Rust.
2. Run the script in the background. It can take a long time, and running it again does no harm:
   - Mac: `sh setup.sh`
   - Windows: `powershell -ExecutionPolicy Bypass -File setup.ps1`
3. Check with `sh check.sh` and start the app with `cargo run`.

rustup fetches the right Rust version by itself; it is named in `rust-toolchain.toml`. If something gets stuck:

- **`cargo` is not found after installing:** the folder `.cargo/bin` in the user's home folder is not in the path yet. Restart the terminal and the agent.
- **`link.exe` not found (Windows):** the C++ tools are missing or incomplete. Run the script again.
- **"Application Control policy has blocked this file" (Windows):** Smart App Control blocks Rust. Do not switch anything off yourself; explain it to the human and let them decide.
- **There is no `sh` (Windows):** `sh` comes with Git. Use Git Bash.

### Commands

| Purpose | Command |
|---|---|
| Start the app | `cargo run` |
| Check everything, before every commit | `sh check.sh` |
| See quickly whether it builds | `cargo check` |
| Zone tests only | `cargo test safety` and `cargo test hostile` |
| One effect as a GIF | `cargo run --bin preview -- anim --effect herz --out heart.gif` |
| Several lasers as a GIF | `cargo run --bin preview -- anim --lasers 3 --mode welle --out wave.gif` |
| All effects as a picture | `cargo run --bin preview -- sheet --out all.png` |

On a Mac, `cargo run` goes through `packaging/run-macos.sh`, which starts endlaser as an app of its own. Do not start `target/debug/endlaser` directly there: macOS then refuses system sound without asking, and the app hears only silence.

Effects have German names in the app and in these commands; the README lists them with their meaning.

### A new effect

1. Implement `Effect` in `src/effects.rs` or a file of its own: `render` returns lines (`Stroke`) in coordinates from -1 to 1, +y is up. Good examples: `Heart` (simple), `LightTrails` in `src/neon.rs` (3D, with state).
2. Add it to `all_effects()`. The zone tests, the auto mode and the preview then pick it up by themselves.
3. Draw sparingly: the laser manages 500 points per 1/60 second, and every separate line costs extra points for the jump. `preview anim` prints the refresh rate; 60 Hz is good, below 30 Hz it flickers.
4. Listen to the music: `ctx.kick()`, `ctx.audio.bass`, `ctx.audio.beat_count`. Take colours from `ctx.color()`, so that the colour knob and the Matrix look work.
5. Make original designs, no logos, characters or intros from films and series.
6. Add it to the README (list of effects).

You do not need `--release` day to day: the libraries are optimised anyway, and changes build much faster without it.

Where things are is described in the README under "Structure".

### More fixed rules

- SVG files never run code. They are turned into lines once when loaded, nothing more.
- Add dependencies only when it is hard to do without, and only with a licence that fits Apache-2.0.
- Only `src/lasercube.rs`, the laser output, and `src/lrclib.rs`, which fetches lyrics, may use the network; a test checks that. `lrclib.rs` talks to lrclib.net only, is off until the human switches it on, and sends nothing but title, artist, album and length.
- The laser output is `src/lasercube.rs`. It has not been tested with a real laser until the README says so. Treat it and `src/lasercube_tests.rs` like the safety files: ask before you change them. It goes dark on every fault and stays dark until a human connects again; every packet ends with a dark point. Never switch the output on yourself, and never let the app remember that it was on.
- Another kind of output implements `LaserOutput`, uses `laser_points()`, sends nothing on `None`, and needs the same watchdogs and tests against a device made of software.
- Write code, comments, documents and commit messages in English. The app's own labels are German; keep new ones German too, so it stays consistent.

### Saving and versions

- Commit only when the human has seen the result and wants to save it, and only when `sh check.sh` passes.
- One thing per commit. Write the message as one sentence the human understands: "Snowflake spins to the beat".
- Versions: `version` in `Cargo.toml`, then `git tag v0.2.0`. There is no changelog; the README says what endlaser can do. New effects and features raise the middle number, fixes the last one.
- Upload (`git push --follow-tags`) only when the human says so.
- Undo with `git revert`. Never rewrite history, never force-push.
- Never commit passwords, credentials or private files.
