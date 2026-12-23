//! SVG import: turns vector artwork into laser strokes.
//!
//! Only static geometry is read. The parser (usvg) never runs code: scripts,
//! event handlers and `foreignObject` are ignored, and this importer also
//! refuses every external reference (linked images, files, URLs). What comes
//! out is a plain list of coloured polylines, "baked" once at load time.
//!
//! Animation comes in two forms, both baked at load: a sequence of SVG files
//! (a folder, sorted by name), or one SVG with declarative animation (SMIL),
//! which `crate::smil` turns into such a sequence. CSS animations and
//! anything scripted are not evaluated.

use std::path::Path;

use anyhow::{Context, anyhow, bail};
use usvg::tiny_skia_path::PathSegment;

use crate::laser::{Rgb, Stroke};
use crate::scan::simplify;
use crate::smil;

/// Largest SVG file accepted. Laser artwork is tiny; anything bigger is
/// almost surely an embedded bitmap or far too detailed to draw.
pub const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// Most frames in a sequence.
pub const MAX_FRAMES: usize = 600;
/// Most points one frame may keep after clean-up.
pub const MAX_POINTS_PER_FRAME: usize = 20_000;
/// Most points all frames together may keep.
pub const MAX_POINTS_TOTAL: usize = 1_000_000;

/// Imported artwork: one frame, or a looped sequence. Coordinates are
/// normalized so the longer side spans -1..1.
#[derive(Clone, Debug, Default)]
pub struct Artwork {
    pub name: String,
    pub frames: Vec<Vec<Stroke>>,
    /// Frames per second for sequences.
    pub fps: f32,
    /// Notes for the user about parts of the file that were left out.
    pub warnings: Vec<String>,
}

impl Artwork {
    pub fn is_empty(&self) -> bool {
        self.frames.iter().all(|f| f.is_empty())
    }

    /// Loads one .svg file (with its declarative animation, if any), or a
    /// folder of .svg files as an animation.
    pub fn load(path: &Path, fps: f32) -> anyhow::Result<Self> {
        let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let files = if path.is_dir() {
            let mut files: Vec<_> = std::fs::read_dir(path)?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")))
                .collect();
            files.sort();
            if files.is_empty() {
                bail!("{} enthält keine SVG-Dateien", path.display());
            }
            if files.len() > MAX_FRAMES {
                bail!("{} Bilder sind zu viele (höchstens {MAX_FRAMES})", files.len());
            }
            files
        } else {
            vec![path.to_path_buf()]
        };
        let mut sources = Vec::new();
        for f in &files {
            let size = std::fs::metadata(f).with_context(|| format!("{} nicht lesbar", f.display()))?.len();
            if size > MAX_FILE_BYTES {
                bail!("{} ist zu groß ({} MB, höchstens {} MB)", f.display(), size / 1_048_576, MAX_FILE_BYTES / 1_048_576);
            }
            sources.push(std::fs::read(f).with_context(|| format!("{} nicht lesbar", f.display()))?);
        }
        let refs: Vec<&[u8]> = sources.iter().map(|s| s.as_slice()).collect();
        Self::from_svg_data(&name, &refs, fps)
    }

    /// Builds artwork from SVG documents already in memory. Several
    /// documents are one frame each. A single document is one frame, or, if
    /// it has declarative animation, one loop of that animation.
    pub fn from_svg_data(name: &str, documents: &[&[u8]], fps: f32) -> anyhow::Result<Self> {
        let mut warnings = Vec::new();
        let mut fps = fps;
        let mut frames = Vec::new();
        if let [single] = documents {
            if let Ok(text) = std::str::from_utf8(single) {
                let baked = smil::bake(text, fps, MAX_FRAMES);
                warnings = baked.warnings;
                let read: anyhow::Result<Vec<_>> = baked.documents.iter().map(|d| read_paths(d.as_bytes())).collect();
                match read {
                    Ok(baked_frames) if !baked_frames.is_empty() => {
                        frames = baked_frames;
                        fps = baked.fps;
                    }
                    Ok(_) => {}
                    Err(e) => warnings.push(format!("Die Animation ließ sich nicht backen ({e}); es wird das Standbild gezeigt.")),
                }
            }
        } else if documents.iter().any(|d| smil::mentions_animation(d)) {
            warnings.push("Animationen innerhalb der Bilder einer Bildfolge werden nicht abgespielt.".into());
        }
        if frames.is_empty() {
            for (i, data) in documents.iter().enumerate() {
                frames.push(read_paths(data).with_context(|| format!("Bild {} von {name}", i + 1))?);
            }
        }
        normalize(&mut frames);
        let mut total = 0;
        for frame in &mut frames {
            clean_up(frame);
            let points: usize = frame.iter().map(|s| s.points.len()).sum();
            if points > MAX_POINTS_PER_FRAME {
                bail!("{name} ist zu detailreich für einen Laser ({points} Punkte in einem Bild)");
            }
            total += points;
        }
        if total > MAX_POINTS_TOTAL {
            bail!("{name} ist zu detailreich für einen Laser ({total} Punkte in {} Bildern)", frames.len());
        }
        let art = Self { name: name.to_string(), frames, fps, warnings };
        if art.is_empty() {
            bail!("{name} enthält keine zeichenbaren Formen");
        }
        Ok(art)
    }
}

/// Parses one SVG document into polylines, in the document's own units.
fn read_paths(data: &[u8]) -> anyhow::Result<Vec<Stroke>> {
    let options = usvg::Options::default();
    // Refuse every external reference: no linked images, no file access.
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let tree = usvg::Tree::from_data(data, &options, &resolvers).map_err(|e| anyhow!("kein gültiges SVG: {e}"))?;
    let size = tree.size();
    let diagonal = size.width().hypot(size.height()).max(1e-6);
    let mut strokes = Vec::new();
    collect(tree.root(), diagonal, 1.0, &mut strokes);
    Ok(strokes)
}

/// Walks the tree. `opacity` is the product of the group opacities above;
/// together with the shape's own opacity it dims the colour, so fades work.
fn collect(group: &usvg::Group, diagonal: f32, opacity: f32, out: &mut Vec<Stroke>) {
    let opacity = opacity * group.opacity().get();
    for node in group.children() {
        match node {
            usvg::Node::Group(g) => collect(g, diagonal, opacity, out),
            usvg::Node::Path(path) if path.is_visible() => {
                let Some((color, own)) = path_color(path) else { continue };
                if opacity * own >= 0.02 {
                    flatten(path, diagonal, color.scaled(opacity * own), out);
                }
            }
            // Bitmaps cannot be drawn by a laser; text needs fonts and is
            // better done with the text effect.
            _ => {}
        }
    }
}

/// The laser colour for a shape: its stroke colour, else its fill colour.
/// Gradients and patterns become white. Dark colours would be invisible, so
/// they become white too (most SVG artwork is black on white). Also returns
/// the paint's opacity.
fn path_color(path: &usvg::Path) -> Option<(Rgb, f32)> {
    let (paint, opacity) = match (path.stroke(), path.fill()) {
        (Some(s), _) => (s.paint(), s.opacity().get()),
        (None, Some(f)) => (f.paint(), f.opacity().get()),
        (None, None) => return None,
    };
    let white = Rgb::new(1.0, 1.0, 1.0);
    let color = match paint {
        usvg::Paint::Color(c) => {
            let rgb = Rgb::new(c.red as f32 / 255.0, c.green as f32 / 255.0, c.blue as f32 / 255.0);
            if rgb.r.max(rgb.g).max(rgb.b) < 0.15 { white } else { rgb }
        }
        _ => white,
    };
    Some((color, opacity))
}

/// Flattens a path's curves into polylines, in absolute document coordinates.
fn flatten(path: &usvg::Path, diagonal: f32, color: Rgb, out: &mut Vec<Stroke>) {
    let transform = path.abs_transform();
    let map = |p: usvg::tiny_skia_path::Point| {
        let mut q = p;
        transform.map_point(&mut q);
        (q.x, q.y)
    };
    // Curve pieces about 1 % of the picture's diagonal long.
    let pieces = |len: f32| ((len / (diagonal * 0.01)).ceil() as usize).clamp(2, 32);
    let d = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1);
    let mut current: Vec<(f32, f32)> = Vec::new();
    let mut finish = |current: &mut Vec<(f32, f32)>| {
        if current.len() > 1 {
            out.push(Stroke::open(std::mem::take(current), color));
        }
        current.clear();
    };
    for segment in path.data().segments() {
        match segment {
            PathSegment::MoveTo(p) => {
                finish(&mut current);
                current.push(map(p));
            }
            PathSegment::LineTo(p) => current.push(map(p)),
            PathSegment::QuadTo(c, p) => {
                let Some(&p0) = current.last() else { continue };
                let (c, p1) = (map(c), map(p));
                let n = pieces(d(p0, c) + d(c, p1));
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    current.push((u * u * p0.0 + 2.0 * u * t * c.0 + t * t * p1.0, u * u * p0.1 + 2.0 * u * t * c.1 + t * t * p1.1));
                }
            }
            PathSegment::CubicTo(c1, c2, p) => {
                let Some(&p0) = current.last() else { continue };
                let (c1, c2, p1) = (map(c1), map(c2), map(p));
                let n = pieces(d(p0, c1) + d(c1, c2) + d(c2, p1));
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    let (a, b, c, e) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    current.push((a * p0.0 + b * c1.0 + c * c2.0 + e * p1.0, a * p0.1 + b * c1.1 + c * c2.1 + e * p1.1));
                }
            }
            PathSegment::Close => {
                if let (Some(&first), Some(&last)) = (current.first(), current.last())
                    && d(first, last) > 1e-6 {
                        current.push(first);
                    }
                finish(&mut current);
            }
        }
    }
    finish(&mut current);
}

/// Scales all frames with one shared transform, so the longer side of their
/// common bounding box spans -1..1, centred, with y pointing up. Sharing the
/// transform keeps an animation from jumping between frames.
fn normalize(frames: &mut [Vec<Stroke>]) {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for p in frames.iter().flatten().flat_map(|s| &s.points) {
        x0 = x0.min(p.0);
        y0 = y0.min(p.1);
        x1 = x1.max(p.0);
        y1 = y1.max(p.1);
    }
    if x0 > x1 {
        return;
    }
    let scale = 2.0 / (x1 - x0).max(y1 - y0).max(1e-6);
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    for p in frames.iter_mut().flatten().flat_map(|s| &mut s.points) {
        *p = ((p.0 - cx) * scale, -(p.1 - cy) * scale);
    }
}

/// Drops invisible specks and needless vertices.
fn clean_up(frame: &mut Vec<Stroke>) {
    for s in frame.iter_mut() {
        s.points = simplify(&s.points, 0.002);
    }
    frame.retain(|s| {
        let len: f32 = s.points.windows(2).map(|w| (w[0].0 - w[1].0).hypot(w[0].1 - w[1].1)).sum();
        len > 0.004
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 100 50">{body}</svg>"#)
    }

    fn load(body: &str) -> anyhow::Result<Artwork> {
        Artwork::from_svg_data("test", &[svg(body).as_bytes()], 12.0)
    }

    #[test]
    fn a_rectangle_becomes_a_closed_normalized_outline() {
        let art = load(r##"<rect x="10" y="10" width="80" height="30" stroke="#ff0000" fill="none"/>"##).unwrap();
        let s = &art.frames[0][0];
        assert_eq!(s.color, Rgb::new(1.0, 0.0, 0.0));
        assert_eq!(s.points.first(), s.points.last(), "outline must be closed");
        let xs: Vec<f32> = s.points.iter().map(|p| p.0).collect();
        let ys: Vec<f32> = s.points.iter().map(|p| p.1).collect();
        let max = |v: &[f32]| v.iter().cloned().fold(f32::MIN, f32::max);
        let min = |v: &[f32]| v.iter().cloned().fold(f32::MAX, f32::min);
        assert!((max(&xs) - 1.0).abs() < 1e-4 && (min(&xs) + 1.0).abs() < 1e-4, "longer side spans -1..1");
        assert!((max(&ys) - 0.375).abs() < 1e-4 && (min(&ys) + 0.375).abs() < 1e-4, "aspect ratio is kept");
    }

    #[test]
    fn curves_are_flattened_and_transforms_applied() {
        let art = load(r##"<g transform="translate(50 25)"><circle r="20" stroke="#00ff00" fill="none"/></g>"##).unwrap();
        let s = &art.frames[0][0];
        assert!(s.points.len() >= 16, "{} points", s.points.len());
        for p in &s.points {
            assert!((p.0.hypot(p.1) - 1.0).abs() < 0.02, "point {p:?} is off the circle");
        }
    }

    #[test]
    fn black_artwork_becomes_white_and_fills_count() {
        let art = load(r##"<path d="M10 10 L90 10 L50 40 Z" fill="#000000"/>"##).unwrap();
        assert_eq!(art.frames[0][0].color, Rgb::new(1.0, 1.0, 1.0));
    }

    #[test]
    fn active_content_and_external_references_are_ignored() {
        let art = load(
            r##"<script>while(true){}</script>
               <rect x="10" y="10" width="80" height="30" stroke="#ff0000" fill="none" onload="alert(1)" onclick="fetch('http://example.com')"/>
               <image xlink:href="file:///etc/passwd" width="10" height="10"/>
               <image xlink:href="http://example.com/a.png" width="10" height="10"/>
               <foreignObject width="10" height="10"><iframe xmlns="http://www.w3.org/1999/xhtml" src="http://example.com"/></foreignObject>
               <animate attributeName="x" from="0" to="100" begin="click" dur="1s" onbegin="alert(2)"/>
               <set attributeName="onload" to="alert(3)" dur="1s"/>
               <set attributeName="xlink:href" to="http://example.com/b.svg" dur="1s"/>
               <use xlink:href="http://example.com/other.svg#thing"/>"##,
        )
        .unwrap();
        // Only the rectangle survives, as plain geometry.
        assert_eq!(art.frames.len(), 1);
        assert_eq!(art.frames[0].len(), 1);
        assert!(art.warnings.iter().any(|w| w.contains("Skripte")));
    }

    #[test]
    fn animated_documents_stay_inert() {
        // The same hostile content next to a real animation: the animation
        // is baked, everything else still has no effect.
        let art = load(
            r##"<script>while(true){}</script>
               <rect x="10" y="10" width="80" height="30" stroke="#ff0000" fill="none" onload="alert(1)">
                 <animate attributeName="width" from="80" to="40" dur="1s" repeatCount="indefinite"/>
               </rect>
               <image xlink:href="file:///etc/passwd" width="10" height="10">
                 <animate attributeName="xlink:href" values="http://example.com/a.png" dur="1s" repeatCount="indefinite"/>
               </image>
               <foreignObject width="10" height="10"><iframe xmlns="http://www.w3.org/1999/xhtml" src="http://example.com"/></foreignObject>"##,
        )
        .unwrap();
        assert_eq!(art.frames.len(), 12);
        assert!(art.frames.iter().all(|f| f.len() == 1), "only the rectangle is drawn");
    }

    fn width(frame: &[Stroke]) -> f32 {
        let xs = frame.iter().flat_map(|s| &s.points).map(|p| p.0);
        xs.clone().fold(f32::MIN, f32::max) - xs.fold(f32::MAX, f32::min)
    }

    #[test]
    fn an_animated_radius_becomes_a_frame_sequence() {
        let art = load(
            r##"<circle cx="50" cy="25" r="10" stroke="#fff" fill="none"><animate attributeName="r" values="10;20;10" dur="2s" repeatCount="indefinite"/></circle>"##,
        )
        .unwrap();
        assert_eq!(art.frames.len(), 24);
        assert_eq!(art.fps, 12.0);
        assert!(art.warnings.is_empty());
        // All frames share one scale: the largest circle (r = 20) spans 2.
        assert!((width(&art.frames[12]) - 2.0).abs() < 0.01, "peak: {}", width(&art.frames[12]));
        assert!((width(&art.frames[0]) - 1.0).abs() < 0.01, "start: {}", width(&art.frames[0]));
        assert!((width(&art.frames[6]) - 1.5).abs() < 0.01, "half way: {}", width(&art.frames[6]));
        assert!((width(&art.frames[18]) - 1.5).abs() < 0.01, "on the way back");
    }

    #[test]
    fn an_animated_rotation_moves_points_around_its_centre() {
        // A spoke from the centre to the right, turning once in 4 s, and a
        // fixed frame so the scale stays put.
        let art = Artwork::from_svg_data(
            "spoke",
            &[svg(r##"<rect x="0" y="0" width="100" height="50" stroke="#fff" fill="none"/>
                     <line x1="50" y1="25" x2="70" y2="25" stroke="#f00"><animateTransform attributeName="transform" type="rotate" from="0 50 25" to="360 50 25" dur="4s" repeatCount="indefinite"/></line>"##)
            .as_bytes()],
            4.0,
        )
        .unwrap();
        assert_eq!(art.frames.len(), 16);
        let tip = |i: usize| {
            let spoke = art.frames[i].iter().find(|s| s.color == Rgb::new(1.0, 0.0, 0.0)).unwrap();
            *spoke.points.iter().max_by(|a, b| a.0.hypot(a.1).total_cmp(&b.0.hypot(b.1))).unwrap()
        };
        // 100 units are 2.0 wide, so the spoke is 0.4 long. SVG's y points
        // down, so a quarter turn clockwise ends up below the centre.
        let close = |p: (f32, f32), q: (f32, f32)| (p.0 - q.0).hypot(p.1 - q.1) < 0.01;
        assert!(close(tip(0), (0.4, 0.0)), "{:?}", tip(0));
        assert!(close(tip(4), (0.0, -0.4)), "{:?}", tip(4));
        assert!(close(tip(8), (-0.4, 0.0)), "{:?}", tip(8));
    }

    #[test]
    fn fades_dim_the_colour_and_hidden_shapes_vanish() {
        let art = load(
            r##"<rect x="0" y="0" width="100" height="50" stroke="#fff" fill="none"><animate attributeName="opacity" values="1;0;1" dur="2s" repeatCount="indefinite"/></rect>
               <circle cx="50" cy="25" r="5" stroke="#0f0" fill="none"><animate attributeName="visibility" values="visible;hidden" calcMode="discrete" dur="2s" repeatCount="indefinite"/></circle>"##,
        )
        .unwrap();
        let rect = |i: usize| art.frames[i].iter().find(|s| s.color.g > 0.0 && s.color.r > 0.0 || s.color.r > 0.0).map(|s| s.color.r);
        assert_eq!(rect(0), Some(1.0));
        assert!((rect(6).unwrap() - 0.5).abs() < 0.01);
        assert_eq!(rect(12), None, "fully transparent shapes are not drawn");
        let dot = |i: usize| art.frames[i].iter().any(|s| s.color == Rgb::new(0.0, 1.0, 0.0));
        assert!(dot(0) && dot(11) && !dot(12) && !dot(23));
    }

    #[test]
    fn unsupported_animation_keeps_the_still_image_and_says_so() {
        let art = load(
            r##"<style>@keyframes blink { 50% { opacity: 0 } }</style>
               <rect x="10" y="10" width="80" height="30" stroke="#ff0000" fill="none"><animate attributeName="x" from="0" to="50" begin="click" dur="1s"/></rect>"##,
        )
        .unwrap();
        assert_eq!(art.frames.len(), 1);
        assert_eq!(art.warnings.len(), 2, "{:?}", art.warnings);
    }

    #[test]
    fn folders_ignore_animation_inside_their_frames() {
        let a = svg(r##"<circle cx="50" cy="25" r="10" stroke="#fff" fill="none"><animate attributeName="r" from="10" to="20" dur="1s" repeatCount="indefinite"/></circle>"##);
        let b = svg(r##"<circle cx="50" cy="25" r="20" stroke="#fff" fill="none"/>"##);
        let art = Artwork::from_svg_data("seq", &[a.as_bytes(), b.as_bytes()], 12.0).unwrap();
        assert_eq!(art.frames.len(), 2);
        assert!((width(&art.frames[0]) - 1.0).abs() < 0.01, "the still image, r = 10");
        assert_eq!(art.warnings.len(), 1);
    }

    #[test]
    fn entity_bombs_are_rejected() {
        let bomb = r#"<?xml version="1.0"?>
<!DOCTYPE svg [
 <!ENTITY a "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa">
 <!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">
 <!ENTITY c "&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;">
 <!ENTITY d "&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;&c;">
 <!ENTITY e "&d;&d;&d;&d;&d;&d;&d;&d;&d;&d;&d;&d;&d;&d;&d;&d;">
 <!ENTITY f "&e;&e;&e;&e;&e;&e;&e;&e;&e;&e;&e;&e;&e;&e;&e;&e;">
 <!ENTITY g "&f;&f;&f;&f;&f;&f;&f;&f;&f;&f;&f;&f;&f;&f;&f;&f;">
]>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><title>&g;</title><rect width="5" height="5" fill="red"/></svg>"#;
        let started = std::time::Instant::now();
        let result = Artwork::from_svg_data("bomb", &[bomb.as_bytes()], 12.0);
        assert!(started.elapsed().as_secs() < 5, "parsing must not blow up");
        // Either refused outright or parsed without expanding to gigabytes.
        if let Ok(art) = result {
            assert_eq!(art.frames[0].len(), 1);
        }
    }

    #[test]
    fn empty_or_broken_files_give_an_error() {
        assert!(load("").is_err());
        assert!(Artwork::from_svg_data("x", &[b"not xml at all"], 12.0).is_err());
    }

    #[test]
    fn a_sequence_shares_one_scale() {
        let small = svg(r##"<rect x="40" y="20" width="10" height="10" stroke="#fff" fill="none"/>"##);
        let large = svg(r##"<rect x="0" y="0" width="100" height="50" stroke="#fff" fill="none"/>"##);
        let art = Artwork::from_svg_data("seq", &[small.as_bytes(), large.as_bytes()], 12.0).unwrap();
        let width = |f: &Vec<Stroke>| {
            let xs = f[0].points.iter().map(|p| p.0);
            xs.clone().fold(f32::MIN, f32::max) - xs.fold(f32::MAX, f32::min)
        };
        assert!((width(&art.frames[1]) - 2.0).abs() < 1e-4);
        assert!((width(&art.frames[0]) - 0.2).abs() < 1e-4, "the small frame stays small");
    }

    #[test]
    fn the_bundled_examples_load() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/svg");
        let tree = Artwork::load(&root.join("tannenbaum.svg"), 12.0).unwrap();
        assert_eq!(tree.frames.len(), 1);
        assert!(tree.frames[0].len() >= 6);
        let jack = Artwork::load(&root.join("hampelmann"), 12.0).unwrap();
        assert_eq!(jack.frames.len(), 12);
        let flake = Artwork::load(&root.join("schneeflocke.svg"), 12.0).unwrap();
        assert_eq!(flake.frames.len(), 48, "one 4 s loop");
        assert!(flake.warnings.is_empty(), "{:?}", flake.warnings);
        // The loop closes: the step from the last frame back to the first
        // is as small as any other step. (The flake's arms swap places over
        // one loop, so compare the pictures as sets of points.)
        let points = |i: usize| flake.frames[i % 48].iter().flat_map(|s| s.points.clone()).collect::<Vec<_>>();
        let step = |i: usize| {
            let (a, b) = (points(i), points(i + 1));
            a.iter().map(|p| b.iter().map(|q| (p.0 - q.0).hypot(p.1 - q.1)).fold(f32::MAX, f32::min)).fold(0.0, f32::max)
        };
        assert!(step(0) > 0.005, "the picture moves");
        assert!(step(47) < step(0) * 1.5, "wrap {} vs step {}", step(47), step(0));
    }
}
