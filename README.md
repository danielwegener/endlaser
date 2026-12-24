# endlaser

**Laser shows that follow the music.** endlaser is an open-source app for Mac and Windows. It listens to whatever your computer is playing, finds the tempo and the beat, and draws matching laser effects live: neon arenas, flights through wireframe mountains, your own text and SVG artwork, even a spinning fried egg. You can play along over MIDI, use several lasers together, or just watch the show in the built-in simulator, without any laser. It is meant for WiFi lasers such as the LaserCube.

> **🤖 AI-generated.** This project is entirely AI-generated: the code, the tests and the documentation, including this page, were written by [Claude](https://claude.com/claude-code), an AI model made by Anthropic, following a human's ideas and instructions. AI makes mistakes, also in safety-critical code. Do not rely on it without checking it yourself, least of all with a real laser.

> **⚠️ Prototype. Use at your own risk.** This is purely a prototype and has never been seriously tested. It can drive LaserCubes over the network, but that has only been tried against a LaserCube made of software, **never with a real laser** (see [the steps for the first test](#a-real-laser)). There is no warranty, and nobody accepts any liability for injuries, damage or anything else that comes from using it. Details are in the [safety warning and disclaimer](#safety-warning-and-disclaimer) below.

## Safety warning and disclaimer

**⚠️ USE IT AT YOUR OWN RISK.**

endlaser can drive class 4 lasers, which includes 2 W and 7 W. Their beams, and also their reflections, can injure eyes and skin instantly and permanently, and can start fires.

- The safety zone, blackout and brightness limit in this app are software. They can fail, and they do **not** replace an emergency stop in someone's hand, a safety zone in the laser itself, or a person watching the whole time.
- Never point a laser at people, animals, vehicles or aircraft, and keep everyone out of the area it can reach.
- Only use such a laser if you know how to do it safely. You are responsible for following the laws, permits and safety rules that apply where you are, and the manufacturer's instructions.

This software is a prototype. It comes "as is", without warranty of any kind. To the extent the law allows, the authors and contributors are not liable for injuries, damage or any other loss that comes from using it. Sections 7 and 8 of the [licence](LICENSE) (Apache-2.0) say this in full.

How the app's own protection works is described under [Safety](#safety).

## What it looks like

![All effects, animated](docs/effects.gif)

![All effects in the Matrix look](docs/matrix-look.gif)

![One text in nine fonts](docs/fonts.png)

![Auto mode on a test song (100 BPM)](docs/show-demo.gif)

![Three lasers side by side, playing together](docs/several-lasers.gif)

![SVG artwork](docs/svg-tannenbaum.gif) ![SVG image sequence](docs/svg-hampelmann.gif) ![Animated SVG](docs/svg-smil.gif)

## What it can do

- **Audio:** system sound by loopback (Mac and Windows, no extra driver), any input, or a built-in demo beat.
- **Analysis:** energy in bass, mids and highs, onsets, tempo (BPM), a beat clock that lines up with the kick drum, and an estimate of the first beat of the bar.
- **Effects:** 26 of them, see [the list below](#effects).
- **SVG import:** one SVG file as artwork, an animated SVG (SMIL), or a folder of SVG files as a looping image sequence. In the app, drag and drop it into the window. Only geometry is read, nothing is executed (see below).
- **Text in real fonts:** any installed TrueType or OpenType font (.ttf, .otf, .ttc) or a font file. The laser draws the outlines of the letters. Three modes: whole text, one word per beat, wave.
- **Lyrics in time with Spotify:** the words of the song that is playing, one after another, see [below](#lyrics-in-time-with-spotify). Off by default.
- **Matrix look:** a switch that turns every effect phosphor green.
- **Auto mode** ("Auto-Regie"): changes effect and colour every 2, 4, 8 or 16 bars.
- **Several lasers:** up to eight, playing together in six ways, side by side or all on one surface, with a test picture to line them up, see [below](#several-lasers).
- **MIDI:** the first eight knobs you turn are assigned to the eight parameters in order. Pads and keys pick an effect.
- **Safety stage:** a zone that cannot be switched off and only changes with three approvals, blackout on the space bar (Escape always goes dark), a brightness limit, and a block against a standing beam (see below).
- **Real lasers:** finds LaserCubes in the network and plays the show on them, each with a safety zone of its own, see [below](#a-real-laser). Off at every start.
- **Simulator:** shows the point stream the way the laser would draw it, with the dark moves if you like.
- **Christmas greeting:** a splash screen with a small laser animation, shown when the app starts. Skip it with any key or a click; switch it off with the checkbox on it, or later under "Startbildschirm". It only exists on the screen and is never sent to a laser.
- **Dry preview** (`preview`): renders images and GIFs without a window and without a laser, also for real songs (MP3, WAV, FLAC, M4A, OGG).

The app's interface and the output of its tools are in German.

## Download

Finished versions, with nothing else to install, are on the [releases page](https://github.com/danielwegener/endlaser/releases). Under "Assets", pick the file for your computer, not "Source code".

The app is not signed: Apple and Microsoft do not know who made it, so your computer warns you the first time. Only continue if the file comes from the page above. The steps below allow this one app and leave your computer's protection switched on.

**Mac** (macOS 14.6 or newer, Apple silicon and Intel): the file ending in `-mac.zip`

1. Double-click the zip and drag `endlaser` into your Applications folder ("Programme").
2. Double-click `endlaser`. macOS says it cannot check the app. Click "Done" ("Fertig"), not "Move to Trash".
3. Open System Settings → Privacy & Security ("Systemeinstellungen → Datenschutz & Sicherheit") and scroll down to "Security" ("Sicherheit"). Click "Open Anyway" ("Dennoch öffnen") next to endlaser and confirm, with your password if asked. The button is there for about an hour after step 2.

From then on a double-click is enough. A new version asks again. When the app first listens to music, macOS asks whether it may record audio; without a yes it hears nothing.

**Windows** (not yet tried on a real machine): the file ending in `-windows.exe`

1. Download the file. If the browser warns that it is rarely downloaded, choose to keep it ("Beibehalten").
2. Double-click it. There is nothing to install or unpack. If "Windows protected your PC" ("Der Computer wurde durch Windows geschützt") appears, click "More info" ("Weitere Informationen"), then "Run anyway" ("Trotzdem ausführen").

If Windows says that Smart App Control ("Intelligente App-Steuerung") blocked the app, there is no exception for a single app, and endlaser does not run on that computer for now. Please do not switch the protection off for it.

## Getting started

Install and build everything, on a Mac:

```bash
sh setup.sh
```

On Windows (not yet tried on a real machine):

```powershell
powershell -ExecutionPolicy Bypass -File setup.ps1
```

Then start the app:

```bash
cargo run
```

On a Mac, `cargo run` wraps the program into a small app of its own, because macOS gives these permissions to apps, not to programs in a terminal. The first time the app listens to system sound, macOS asks whether it may; without a yes it hears only silence. After a new build macOS may ask again. If no sound arrives, check System Settings → Privacy & Security → "Screen & System Audio Recording" ("Aufnahme von Bildschirm & Systemaudio").

## Effects

| Name in the app | What it shows |
|---|---|
| Puls-Ringe | Rings that pulse to the beat |
| Lissajous | Lissajous curves |
| Tunnel | A flight through a tunnel of polygons |
| Strahlenfächer | A fan of beams |
| Spektrum-Welle | A wave shaped by the spectrum |
| Spirograph, Rose | Spirograph and rose curves |
| 3D-Körper | Spinning wireframe solids |
| Herz, Stern | Heart and star |
| Kreis-Welle | The real waveform as a ring |
| Warp-Echos | A shape with trailing, bent echoes |
| Spektrum-Gitter | The spectrum as a wireframe landscape |
| Code-Regen | Falling columns of glyphs |
| Binär-Strom | Running zeros and ones |
| Gitterflug | A flight over a wireframe grid |
| Zeitlupe | A shot in slow motion that leaves rings in the air |
| Lichtbahnen | A neon arena in 3D |
| 3D-Gitterflug | A flight through a winding valley between wireframe mountains |
| Grabenflug | An attack run in the look of old arcade games: a sphere, a trench, a missile, a bang |
| Spiegelei | A fried egg that spins in 3D and is tossed now and then |
| Text | Your own text: whole, word by word, or as a wave |
| Terminal | Your own text, typed with a block cursor |
| Titel | A title sequence for your own text |
| Songtext | The words of the song playing in Spotify, as they are sung |
| Grafik | Imported SVG artwork |

- **Kreis-Welle, Warp-Echos and Spektrum-Gitter** are shapes from classic music visualisers (MilkDrop, AVS, WhiteCap), rebuilt for lines.
- **Matrix style:** Code-Regen, Binär-Strom, Gitterflug, Zeitlupe and Terminal are always green. The glyphs are invented: each is one line through a 3×4 grid.
- **Lichtbahnen:** runners pull walls of light across a floor grid and turn at right angles on the beat while the camera circles the scene (speed and direction are on the rotation knob). Two runners in opposite colours, three from three quarters complexity. The colours stay put when the auto mode changes colour.
- **3D-Gitterflug:** the mountains rise with the bass and jump on the beat, and hide what is behind them. The rotation knob sets how far the flight leans into the bends. From half complexity a sun stands on the horizon; from three quarters there are more mountains, at 30 instead of 60 Hz.
- **Grabenflug:** a story in 32 beats that starts over by itself: a wireframe sphere comes closer, we dive into the trench around it, dodge towers and beams, and a missile goes into the shaft at its end. The shot falls on the first beat of a bar, the bang one bar later. With the speed knob the story takes 64, 32 or 16 beats; a new speed starts at the next fitting bar. The rotation knob sets how far the flight leans when it dodges. In the auto mode it starts late enough that the bang is always seen before the next effect. At normal complexity most of it runs at 60 Hz, a few busy moments at 30; more complexity adds lines and means 30 Hz more often.
- **Spiegelei:** the yolk hops on the kick, the egg white trembles with the bass. On the first beat of a bar the egg is tossed as if from a pan, turns over and lands two beats later with a wobble: every 8, 4 or 2 bars, depending on the speed knob, and always in the first bars after it is switched on. The rotation knob sets how fast and which way it spins; in the middle it stands still. From half complexity it lies in a pan, from three quarters fat splashes around it. With the colour knob at its default it has the colours of a real egg, and it keeps its colours when the auto mode changes colour.
- **Titel:** 32 beats long, a good two thirds of it build-up. A line opens under each row, the letters grow out of it one by one (or are written by the beam, from half complexity), the title stands and pulses, then everything folds back into the line. The colour knob alone sets the colour.

## Several lasers

The app starts with one laser. Under "Laser" you add more, large or small, up to eight. The simulator shows them all; when the pictures are side by side, a click on one selects that laser. Everything is remembered for the next start.

How they play together ("Zusammenspiel"):

| Name in the app | What happens |
|---|---|
| Alle gleich | Every laser shows the same picture |
| Gespiegelt | The lasers on the right show it the other way round |
| Welle | The picture runs from left to right, each laser a little later; the distance is set in beats |
| Abwechselnd | One laser per beat, from left to right |
| Breitbild | One wide picture across all of them; each laser shows the piece in its place |
| Aufgeteilt | Each laser draws another part of the same lines |

"Bilder nebeneinander" puts the pictures side by side. "auf einer Fläche" is for lasers that all aim at the same surface: their pictures lie on top of each other. With "Aufgeteilt" they then draw one picture together, and in fog its beams come from several directions; "Breitbild" gives each laser an upright strip of it. "Strahlen im Nebel zeigen" shows this in the simulator.

**Light adds up** where several lasers hit the same spot. The brightness limit counts for each laser alone. So the auto mode never uses "Alle gleich" on one surface.

With "wechselt mit" switched on, the auto mode changes this too, together with the effect. Choosing one yourself switches it off.

Lining them up:

1. **Standort (place):** where the laser's picture is, from left to right, counted in picture widths. Two pictures 1 apart touch each other. The wave, the turns, the mirroring and the wide picture all go by it.
2. **Kalibrieren (calibrate):** every laser shows a test picture with a frame, a cross and its number. Shift, size, width, angle, trapezoid, mirroring and brightness are set for each laser. The trapezoid straightens the picture of a laser that stands off to the side. When the frames of neighbours touch and are level, a wide picture joins up at the seams. On one surface, all frames and crosses have to lie exactly on top of each other.

"klein" (small) only makes the simulator draw a laser dimmer. To match a large laser to a small one, turn down the large one's brightness in the calibration.

**Calibration moves the picture, never the zone.** Every laser has a safety stage of its own, and calibration comes before it. Whatever is pushed out of the zone stays dark. Blackout and the brightness limit apply to all lasers at once.

**Every laser has a zone of its own.** The zone dialog under "Sicherheit" (safety) shows the zone of the laser selected under "Laser" and names it. Each zone needs its own three approvals, and an approval counts for that laser only. A new laser starts with the standard zone, which nobody has approved, so it gets no light. If the zone of one laser is damaged, or its file belongs to another laser, all lasers stay dark until a human has set it again.

**An approval is for one device.** It counts for the real laser (its hardware address) the zone was checked with. Give the laser in the app another device, and everything goes dark and that device gets no light until its own zone has been approved. The first zone of a new device starts small, in the middle.

**Dead areas.** Inside its zone a laser can have up to eight rectangles that stay dark ("+ Toter Bereich" in the zone dialog), for example for a window or a mirror. They need the same three approvals, also to take one away. While the dialog is open, the laser it is about shows the outlines of the new zone (green) and of the dead areas (red), and all others are dark. So you can see on the wall where they are. What reaches beyond the zone that counts so far shows only after you have approved it, so widen a zone step by step.

The mirrors in a laser lag behind and cut corners. So a line already goes dark a little before a dead area and comes back some way behind it: how far depends on how fast the picture is drawn. The calculation allows for mirrors that need up to 7 points to follow (0.23 ms at 30,000 points per second) and adds a margin of 0.03. Mirrors that are slower or overshoot further are not covered. Leave room, and check on the wall.

## A real laser

endlaser speaks the manufacturer's network protocol for the LaserCube WiFi and the LaserCube Ultra MK2. Other LaserCubes may answer too; nobody has tried. **None of this has been tested with a real laser yet**, so take the first test seriously.

**Before you start**

- The laser and the computer are in the same network. If each LaserCube opens its own WiFi, only one can be reached at a time; for several, connect them all to one router. A cable is better than WiFi: lost packets show as short gaps.
- LaserOS is closed. Two programs must not drive the same laser.
- The laser points at an empty, matt wall. Nobody is in front of it, nothing reflects, and one person holds the emergency stop (the laser's own switch or its power plug) the whole time.
- Follow the manufacturer's instructions for protective eyewear, and the law where you are.

**The first light**

1. Start endlaser, choose the laser under "Laser", and click "Suchen" (search) next to "Gerät" (device). macOS asks whether endlaser may look for devices in the local network: allow it. If nothing is found, type the laser's address and search again.
2. Choose the laser that was found as "Gerät". Everything goes dark (blackout).
3. Click "Laser-Ausgabe einschalten …" (switch laser output on). This also switches blackout on and limits the brightness to 10 %. The laser is connected but dark, because its zone has not been approved.
4. Set the zone under "Sicherheit" (safety). Leave it small for now, in the middle. Check where the light can go, then give the three approvals.
5. Only now switch blackout off (space bar). The show appears, small and dim. Escape makes everything dark again; try that first.
6. While it plays, pull the network cable or switch the WiFi off. **The laser must go dark within a moment and must not leave a standing dot.** If it does not, switch it off and do not use it with endlaser.
7. Now widen the zone step by step, and mark dead areas. While the zone dialog is open, the laser draws the outlines of the new zone and its dead areas on the wall.
8. Do the same with the next laser. Raise the brightness last.

**What switches the light off by itself:** no new picture for a quarter of a second (the app hangs, or its window is hidden and the computer puts it to sleep), points the laser no longer confirms, no answer for three seconds, another device at the same address, a laser that reports it is too hot, and closing the app. After a fault the laser stays dark until you click "Neu verbinden" (connect again). Keep the endlaser window visible during a show, and keep the computer from going to sleep.

**What it cannot do:** if the connection breaks, no command to switch off gets through. The laser then plays the points it still has, up to 50 milliseconds, and every packet ends with a dark point. The specification does not say what a laser does when it runs out of points. That is why step 6 matters.

## Preview without a laser

```bash
# all effects as one picture, or animated as a GIF
cargo run --bin preview -- sheet --out sheet.png
cargo run --bin preview -- sheet --out sheet.gif --size 200

# one text in several fonts, with the refresh rate for each
cargo run --bin preview -- text --text "LASER SHOW" --fonts "Futura Bold,Impact,Zapfino" --out fonts.png

# text as an animation, one word per beat
cargo run --bin preview -- anim --effect text --text "MERRY CHRISTMAS" --font "Futura Bold" --complexity 0.5 --out text.gif

# SVG artwork, or a folder of SVGs as an image sequence
cargo run --bin preview -- anim --effect grafik --svg examples/svg/tannenbaum.svg --out tree.gif
cargo run --bin preview -- anim --effect grafik --svg examples/svg/hampelmann --svg-fps 12 --out jumping-jack.gif

# animated SVG (SMIL): baked into an image sequence when loaded
cargo run --bin preview -- anim --effect grafik --svg examples/svg/schneeflocke.svg --out snowflake.gif

# search the installed fonts
cargo run --bin preview -- fonts --filter futura

# Matrix style: the code rain alone, or the whole show in green
cargo run --bin preview -- anim --effect code-regen --out rain.gif
cargo run --bin preview -- anim --look matrix --text "WAKE UP" --out matrix.gif

# light trails in cyan and orange; --complexity 0.9 adds the third runner
cargo run --bin preview -- anim --effect lichtbahnen --hue 0.52 --out trails.gif

# title sequence with your own text; --complexity 0.8 writes the letters
cargo run --bin preview -- anim --effect titel --text "ENDLASER" --hue 0.02 --seconds 16 --out title.gif

# the Christmas greeting from the app's start
cargo run --bin preview -- splash --out splash.gif

# 10 seconds of auto mode to the demo beat
cargo run --bin preview -- anim --out show.gif

# three lasers and one wide picture; the test picture for lining them up
cargo run --bin preview -- anim --lasers 3 --mode breitbild --effect spektrum-welle --out wide.gif
cargo run --bin preview -- anim --lasers 3 --test-picture on --seconds 1 --out test-picture.gif

# three lasers on one surface, each drawing a part, with the beams in fog
cargo run --bin preview -- anim --lasers 3 --overlay on --mode aufgeteilt --effect stern --fog on --out fog.gif

# a song from second 60, for 20 seconds, only the tunnel
cargo run --bin preview -- anim --audio song.mp3 --start 60 --seconds 20 --effect tunnel --out tunnel.gif
```

Options for `anim`:

| Option | Meaning |
|---|---|
| `--audio` | `demo` or a file (MP3, WAV, FLAC, M4A, OGG) |
| `--start`, `--seconds` | the section, in seconds |
| `--effect` | `auto`, a name or a number |
| `--still` | also saves the last picture as a PNG |
| `--look` | `bunt` (colourful, the default) or `matrix`: all effects in green |
| `--complexity` | 0 to 1: the variant of the effect; for text, the mode |
| `--hue` | 0 to 1: the colour knob (0 = red, 0.33 = green, 0.66 = blue) |
| `--svg`, `--svg-fps` | an SVG file or a folder of SVG files, and the image sequence's frames per second |
| `--text`, `--font` | text (`\\n` for a line break) and font (name or file) |
| `--lyrics` | an `.lrc` file for the effect Songtext; it runs from `--start` |
| `--lasers` | how many lasers play together (1 to 8), or their sizes: `groß,klein` |
| `--mode` | how they play together: `gleich`, `gespiegelt`, `welle`, `abwechselnd`, `breitbild`, `aufgeteilt`, or `auto` (the default): the auto mode changes it |
| `--overlay` | `on`: all lasers aim at one surface |
| `--fog` | `on` also shows the beams in fog |
| `--test-picture` | `on` shows the test picture for calibration |
| `--fps` | frames per second, a divisor of 60 |
| `--size` | edge length in pixels, for each laser |
| `--out` | output file |

The preview uses exactly the same pipeline as the app. It exposes several scanner frames per GIF frame, the way a camera sees a real laser. Four lamps at the bottom left show the bar; red is the first beat.

## Structure

```
audio (loopback/input/file) → analysis (bands, onsets, BPM, beat, bar)
        ↓                           ↑ midi (knobs → parameters, pads → effects)
show::ShowEngine → effects (vector strokes)
        → lasers (each laser's share of the picture, calibration)
   then for each laser on its own:
        → scan (dark moves, dwell points, point budget)
        → safety (can only take light away)
        → simulator window | render (preview) | lasercube (real lasers)
```

| File | Contents |
|---|---|
| `src/laser.rs` | Data model: points and strokes, normalised to -1..1 |
| `src/analysis.rs` | Real-time music analysis and the demo track |
| `src/effects.rs` | Effects and the eight parameters |
| `src/matrix.rs` | Matrix-style effects and their glyphs |
| `src/neon.rs` | Lichtbahnen: the neon arena in 3D |
| `src/flight.rs` | 3D-Gitterflug: the flight between the mountains |
| `src/trench.rs` | Grabenflug: the script of the attack run, its camera and its scenes |
| `src/egg.rs` | Spiegelei: the fried egg, its spin and its tosses |
| `src/title.rs` | Title sequence for the text |
| `src/songtext.rs` | Songtext: the words of the song as they are sung |
| `src/now_playing.rs` | Asks Spotify which song is playing, and where in it |
| `src/lyrics.rs` | Reads lyrics with time stamps (LRC) and finds the file for a song |
| `src/lrclib.rs` | Fetches lyrics from lrclib.net; the only file besides the laser output that uses the network |
| `src/songs.rs` | The app's side of the lyrics: controls, looking up, timing |
| `src/show.rs` | Show engine: auto mode, pulses, and a scanner and safety stage for each laser |
| `src/lasers.rs` | Several lasers: place, calibration, playing together, test picture |
| `src/splash.rs` | Christmas greeting at the start |
| `src/settings.rs` | What the app remembers: the greeting switch, the lasers and their calibration, the lyrics' settings |
| `src/scan.rs` | Strokes → a point stream a scanner can follow |
| `src/svg.rs` | SVG import: shapes → polylines, once when loaded |
| `src/smil.rs` | Declarative SVG animation (SMIL) → image sequence, once when loaded |
| `src/font.rs` | Loading fonts, letter outlines as polylines |
| `src/safety.rs` | Safety stage and zone |
| `src/safety_tests.rs` | Zone tests across all effects |
| `src/hostile_tests.rs` | Hostile animations and settings against the zone |
| `src/zone_dialog.rs` | The dialog that changes the zone |
| `src/lasercube.rs` | Output to LaserCubes, with its watchdogs |
| `src/lasercube_tests.rs` | The output against a LaserCube made of software |
| `src/outputs.rs` | The app's side of it: searching, assigning, switching on and off |
| `src/guard.rs` | Test: only the zone dialog changes a zone, only the laser output and the fetching of lyrics use the network |
| `src/render.rs`, `src/bin/preview.rs` | Dry renderer and preview tool |
| `src/audio.rs`, `src/decode.rs` | Audio capture and song decoding |
| `src/midi.rs`, `src/app.rs` | MIDI and user interface |

## Text and fonts

- The laser draws **outlines**. Bold, plain fonts such as Futura Bold or Helvetica Bold look best.
- Every letter costs points. If a picture does not fit into one pass, the laser takes up to three. The refresh rate then drops from 60 to 30 or 20 Hz, and a real laser flickers more. The preview prints the refresh rate.
- Very ornate fonts (Chalkduster, Papyrus) have more detail than a laser can draw. The scanner then drops specks and smooths the shapes instead of cutting text off.
- **Fonts are licensed software.** This repository contains none. The app loads what is installed on the computer. Brand and film fonts are also subject to trademark and licence rights.

## Lyrics in time with Spotify

With "Songtext mitlaufen lassen" switched on, endlaser asks the Spotify app about once a second which song is playing and where in the song it is, and the effect "Songtext" shows the words as they are sung. Up to nine letters share the picture; the word being sung is bright, the next one dim. In instrumental parts and pauses a quiet line waits; it draws together shortly before the singing goes on. Without a song the effect shows your own text, word by word.

- **Asking Spotify:** on a Mac through AppleScript, on Windows through the system's media session (not yet tried on a real machine). It only reads; it never controls Spotify and needs no login. The first time, macOS asks whether endlaser may control Spotify; after a new build it may ask again. If you said no, change it under System Settings → Privacy & Security → Automation ("Automation").
- **Your own files:** lyrics with time stamps in the LRC format (`.lrc`), best named `Artist - Title.lrc`. Drop a folder of them onto the window, or a single file for the song that is playing. The folder is searched first.
- **From the internet:** "Songtexte im Internet suchen" asks [LRCLIB](https://lrclib.net), a free collection. It is off until you switch it on. Title, artist, album and length of each song you play are then sent there, with the name and version of this program, and nothing else (like every web server it sees your internet address). What comes back is only read as text, kept in memory and never saved. Each song is asked for once, and after a fault endlaser waits at least a minute.
- **Timing:** most files have a time for each line only, so endlaser spreads the words over the line by their length. "Verzögerung" shifts the words by up to three seconds, for example for wireless speakers.
- **Lyrics are protected by copyright.** This repository contains none; whoever performs them in public has to clear the rights.

To try it without Spotify, with a file of your own:

```bash
cargo run --bin preview -- anim --effect songtext --lyrics my-song.lrc --start 30 --out lyrics.gif
```

## SVG import

SVG files can contain scripts, references to other files, and animations. endlaser therefore reads them according to the two secure modes of the SVG specification: "secure static mode" for still images and "secure animated mode" for declarative animations (the way browsers treat an SVG in an `<img>`).

- **No code.** `<script>`, event attributes such as `onload`, and `<foreignObject>` are ignored. The program contains no JavaScript interpreter, so there is nothing code could break out of.
- **No outside sources.** Linked images, files and URLs are not loaded. The import does not access the network.
- **Baked once.** Loading produces a fixed list of coloured polylines, or a fixed image sequence for animations. After that the SVG is not touched again.
- **Limits.** At most 5 MB per file, 600 images per sequence, 20,000 points per image and one million points in total. The XML parser limits entity expansion and nesting.

What is drawn: paths, lines, rectangles, circles, ellipses and polygons, with all transforms. The colour comes from the stroke, otherwise from the fill. Black becomes white, because black means "off" to a laser. Opacity (`opacity`) dims the colour. Bitmaps and text in SVGs are skipped (convert text to paths first). Hidden lines are not removed: the laser draws every outline, even where a shape covers it in the original.

### Animations

There are two ways, and both are baked once when loaded:

1. **Image sequence:** a folder of SVG files, sorted by name, played in a loop. All images share one scale so nothing jumps.
2. **Animated SVG (SMIL):** a single SVG file with declarative animation is converted into an image sequence. Declarative means the file only describes which value changes to what in which time. Nothing is executed.

Supported in SMIL:

- `<animate>` for numbers and lengths, colours, point lists and paths (`d`, with the same structure), with `from`/`to`/`by`/`values`, `keyTimes`, `calcMode` (`linear`, `discrete`, `spline` with `keySplines`) and `additive`.
- `<animateTransform>` for `translate`, `scale`, `rotate`, `skewX` and `skewY`, also with `additive="sum"`.
- `<animateMotion>` along `path`, `<mpath>` or `from`/`to`/`values`, at constant speed.
- `<set>`.
- Timing: `dur`, `begin` and `end` as a fixed time, `repeatCount`, `repeatDur`, `fill="freeze"`.

Not supported, and ignored with a notice (the shape then stays at rest):

- Animations that wait for an event (`begin="click"`, `begin="other.end"`) and those without a fixed duration.
- CSS animations (`@keyframes`) and anything with JavaScript.
- Animating event attributes, references (`href`), `id`, `class` and `style`.
- `rotate` in `animateMotion`, `keyPoints` and `accumulate`.
- SVGs with their own XML entities (loaded as a still image).
- Animations inside the single images of an image sequence.

Which loop is baked: if animations repeat forever, the loop is their least common period, starting when all of them have begun. So 1 s and 1.5 s become 3 s. If no animation is endless, everything runs through once from the start. The loop is at most 20 s long and has at most 600 images; at most 500 animations are evaluated. It is sampled at 12 frames per second (`--svg-fps`).

The parser is [usvg](https://github.com/linebender/resvg) (Rust, Apache-2.0/MIT), built here without its text, font and file features. usvg and the XML parser roxmltree forbid `unsafe` code in their own source.

## Developing

How to develop endlaser with a coding agent, even without programming skills, is described in [AGENTS.md](AGENTS.md). `sh check.sh` checks everything before a commit.

## Safety

Read [the warning](#safety-warning-and-disclaimer) first. This section describes what the software does, and what it cannot do.

- **Safety zones belong in the laser, not in the app.** LaserCube Ultra MK2 and Pro apply their own safety zone in Ether Dream mode and in playlist mode. In LaserOS mode, that is with the raw UDP protocol, they do not. According to the documentation, older LaserCubes (WiFi, first Ultra) have no zone of their own at all.
- The app's safety stage is a **second** line of defence. It blanks whatever leaves or enters the zone, limits the brightness, and darkens a picture when the light concentrates on one point.
- **The zone has no off switch.** It only changes in the zone dialog, with three approvals: blackout on, type a phrase, confirm that the new area has been checked. It is stored outside the project folder, so no update changes it. If the file is damaged or was edited by hand, everything stays dark. Until a human has set a laser's zone, that laser gets no light.
- **Tests guard it.** Every effect runs through several zones, plus whole shows, random points and animations that try to break out on purpose. A coding agent changes the safety files and their tests only after a human has said yes ([AGENTS.md](AGENTS.md)).
- LaserCubes do **not** reliably go dark by themselves when the connection breaks. The laser output has watchdogs against that ([details](#a-real-laser)), but software cannot replace a wired connection and an emergency stop in someone's hand.

## Next steps

- Testing the laser output with real lasers.
- Ether Dream (TCP 7765) as a second kind of output, for devices that then apply a zone of their own.
- Analysing whole songs in advance: first beat of the bar, sections such as verse, chorus and drop, and a show timeline made from them.
- Transitions between effects, MIDI templates for APC40 and APC mini.
- Stroke fonts (one line instead of an outline) for small or long text.

## Licence

Apache-2.0, see [LICENSE](LICENSE).

## Note on AI

Most of the code in this repository was created with AI assistance (Claude Code by Anthropic), under human direction, selection and review. Commits carry a `Co-Authored-By` note for this. Whether purely AI-generated code is protected by copyright is legally unsettled; the licence applies as far as protection exists.
