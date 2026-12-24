//! Text as laser vectors: loads TrueType/OpenType fonts (.ttf, .otf, .ttc)
//! and turns glyph outlines into polylines.
//!
//! The laser draws each glyph's outline (hollow letters), the way most laser
//! software renders TTF text. Fewer, bolder letters look best: every curve
//! costs scanner points.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, anyhow};
use ttf_parser::{Face, OutlineBuilder, PlatformId, name_id};

use crate::lyrics::Sung;

/// A font file entry; collections (.ttc) list one entry per face.
#[derive(Clone, Debug, PartialEq)]
pub struct FontInfo {
    pub name: String,
    pub path: PathBuf,
    pub index: u32,
}

/// Folders where the operating system keeps installed fonts.
fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if cfg!(target_os = "macos") {
        dirs.push("/System/Library/Fonts".into());
        dirs.push("/System/Library/Fonts/Supplemental".into());
        dirs.push("/Library/Fonts".into());
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Library/Fonts"));
        }
    } else if cfg!(target_os = "windows") {
        let windir = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| "C:\\Windows".into());
        dirs.push(windir.join("Fonts"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
        }
    } else {
        dirs.push("/usr/share/fonts".into());
        dirs.push("/usr/local/share/fonts".into());
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/share/fonts"));
        }
    }
    dirs
}

/// All installed fonts with an outline table, sorted by name.
pub fn system_fonts() -> Vec<FontInfo> {
    let mut out = Vec::new();
    for dir in font_dirs() {
        collect(&dir, 0, &mut out);
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out.dedup_by(|a, b| a.name == b.name);
    out
}

fn collect(dir: &Path, depth: usize, out: &mut Vec<FontInfo>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && depth < 3 {
            collect(&path, depth + 1, out);
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        if !matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "otc") {
            continue;
        }
        // Map the file instead of reading it: only the name and character
        // tables are touched, and some font files are over 100 MB.
        let Ok(file) = std::fs::File::open(&path) else { continue };
        // SAFETY: the map is read-only and dropped before this loop turn
        // ends; a font file changing underneath could only garble this
        // one entry's name.
        #[allow(unsafe_code)]
        let Ok(data) = (unsafe { memmap2::Mmap::map(&file) }) else { continue };
        let faces = ttf_parser::fonts_in_collection(&data).unwrap_or(1);
        for index in 0..faces {
            if let Ok(face) = Face::parse(&data, index)
                && face.glyph_index('A').is_some() {
                    out.push(FontInfo { name: face_name(&face, &path), path: path.clone(), index });
                }
        }
    }
}

fn face_name(face: &Face, path: &Path) -> String {
    let get = |id| {
        let names = || face.names().into_iter().filter(move |n| n.name_id == id);
        // Prefer a Unicode name; older Mac fonts only carry Mac Roman ones,
        // whose ASCII range is enough for font names.
        names().find_map(|n| n.to_string()).or_else(|| {
            names()
                .find(|n| n.platform_id == PlatformId::Macintosh && n.encoding_id == 0 && n.language_id == 0)
                .map(|n| n.name.iter().map(|&b| if b.is_ascii() { b as char } else { '?' }).collect())
        })
    };
    get(name_id::FULL_NAME)
        .or_else(|| get(name_id::FAMILY))
        .unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned())
}

/// A loaded font. Cheap to clone.
#[derive(Clone)]
pub struct VectorFont {
    pub info: FontInfo,
    data: Arc<Vec<u8>>,
}

impl VectorFont {
    pub fn load(info: &FontInfo) -> anyhow::Result<Self> {
        let data = std::fs::read(&info.path).with_context(|| format!("{} nicht lesbar", info.path.display()))?;
        Face::parse(&data, info.index).map_err(|e| anyhow!("{}: {e}", info.path.display()))?;
        Ok(Self { info: info.clone(), data: Arc::new(data) })
    }

    /// Loads a font file directly (first face of a collection).
    pub fn from_path(path: &Path) -> anyhow::Result<Self> {
        let data = std::fs::read(path).with_context(|| format!("{} nicht lesbar", path.display()))?;
        let face = Face::parse(&data, 0).map_err(|e| anyhow!("{}: {e}", path.display()))?;
        let info = FontInfo { name: face_name(&face, path), path: path.to_path_buf(), index: 0 };
        Ok(Self { info, data: Arc::new(data) })
    }

    /// A bold, plain sans serif that is installed on most systems.
    pub fn default_font(fonts: &[FontInfo]) -> Option<Self> {
        const PREFERRED: [&str; 8] = [
            "Helvetica Bold",
            "Arial Bold",
            "Avenir Next Bold",
            "Helvetica Neue Bold",
            "DejaVu Sans Bold",
            "Liberation Sans Bold",
            "Helvetica",
            "Arial",
        ];
        PREFERRED
            .iter()
            .find_map(|want| fonts.iter().find(|f| f.name.eq_ignore_ascii_case(want)))
            .or_else(|| fonts.first())
            .and_then(|f| Self::load(f).ok())
    }

    /// Finds a font by (part of) its name, case-insensitive; exact names win.
    pub fn find(fonts: &[FontInfo], name: &str) -> Option<Self> {
        let lower = name.to_lowercase();
        fonts
            .iter()
            .find(|f| f.name.to_lowercase() == lower)
            .or_else(|| fonts.iter().find(|f| f.name.to_lowercase().contains(&lower)))
            .and_then(|f| Self::load(f).ok())
    }

    /// True if the font can draw this character.
    pub fn knows(&self, ch: char) -> bool {
        Face::parse(&self.data, self.info.index).is_ok_and(|face| face.glyph_index(ch).is_some())
    }

    /// Lays out one line of text. Units: 1.0 = the font's em size; the
    /// baseline is at y = 0 and x starts at 0.
    pub fn layout_line(&self, text: &str) -> TextShape {
        let face = Face::parse(&self.data, self.info.index).expect("checked when loading");
        let upem = face.units_per_em() as f32;
        let mut shape = TextShape::default();
        let mut pen = 0.0;
        for ch in text.chars() {
            let Some(gid) = face.glyph_index(ch).or_else(|| face.glyph_index('?')) else { continue };
            let mut b = Flattener { scale: 1.0 / upem, dx: pen, contours: Vec::new(), current: Vec::new() };
            face.outline_glyph(gid, &mut b);
            b.finish();
            if !b.contours.is_empty() {
                let first = shape.contours.len();
                shape.glyphs.push(first..first + b.contours.len());
            }
            shape.contours.extend(b.contours);
            pen += face.glyph_hor_advance(gid).unwrap_or(0) as f32 / upem;
        }
        shape.width = pen;
        shape.cap_height = face.capital_height().map(|h| h as f32 / upem).unwrap_or(0.7);
        shape
    }
}

/// Polylines of a laid-out text, in em units.
#[derive(Clone, Debug, Default)]
pub struct TextShape {
    pub contours: Vec<Vec<(f32, f32)>>,
    /// Which contours belong to each visible letter, in reading order.
    pub glyphs: Vec<std::ops::Range<usize>>,
    pub width: f32,
    pub cap_height: f32,
}

impl TextShape {
    pub fn is_empty(&self) -> bool {
        self.contours.is_empty()
    }
}

/// Collects glyph outlines as polylines, flattening Bézier curves.
struct Flattener {
    scale: f32,
    dx: f32,
    contours: Vec<Vec<(f32, f32)>>,
    current: Vec<(f32, f32)>,
}

/// Largest allowed length of one flattened curve piece, in em.
const CURVE_STEP: f32 = 0.06;

impl Flattener {
    fn pt(&self, x: f32, y: f32) -> (f32, f32) {
        (self.dx + x * self.scale, y * self.scale)
    }
    fn last(&self) -> (f32, f32) {
        *self.current.last().unwrap_or(&(self.dx, 0.0))
    }
    fn finish(&mut self) {
        if self.current.len() > 1 {
            self.contours.push(std::mem::take(&mut self.current));
        }
        self.current.clear();
    }
}

fn pieces(len: f32) -> usize {
    ((len / CURVE_STEP).ceil() as usize).clamp(2, 24)
}

fn d(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

impl OutlineBuilder for Flattener {
    fn move_to(&mut self, x: f32, y: f32) {
        self.finish();
        let p = self.pt(x, y);
        self.current.push(p);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.pt(x, y);
        self.current.push(p);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (p0, c, p1) = (self.last(), self.pt(x1, y1), self.pt(x, y));
        let n = pieces(d(p0, c) + d(c, p1));
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            self.current.push((u * u * p0.0 + 2.0 * u * t * c.0 + t * t * p1.0, u * u * p0.1 + 2.0 * u * t * c.1 + t * t * p1.1));
        }
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (p0, c1, c2, p1) = (self.last(), self.pt(x1, y1), self.pt(x2, y2), self.pt(x, y));
        let n = pieces(d(p0, c1) + d(c1, c2) + d(c2, p1));
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            let (a, b, c, e) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            self.current.push((
                a * p0.0 + b * c1.0 + c * c2.0 + e * p1.0,
                a * p0.1 + b * c1.1 + c * c2.1 + e * p1.1,
            ));
        }
    }
    fn close(&mut self) {
        if let (Some(&first), Some(&last)) = (self.current.first(), self.current.last())
            && d(first, last) > 1e-6 {
                self.current.push(first);
            }
        self.finish();
    }
}

/// What the text effect shows: the whole text and each word on its own,
/// laid out once whenever text or font change.
#[derive(Clone, Default)]
pub struct TextLayouts {
    pub text: String,
    pub font: Option<VectorFont>,
    /// One shape per line of the text.
    pub lines: Vec<TextShape>,
    /// One shape per word, for the word-by-word mode.
    pub words: Vec<TextShape>,
    /// The lyrics of the song that is playing, while that is switched on.
    pub song: Option<Sung>,
}

impl TextLayouts {
    pub fn new(text: &str, font: Option<VectorFont>) -> Self {
        let (lines, words) = match &font {
            Some(f) => (
                text.lines().map(|l| f.layout_line(l.trim())).filter(|s| !s.is_empty()).collect(),
                text.split_whitespace().map(|w| f.layout_line(w)).filter(|s| !s.is_empty()).collect(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        Self { text: text.to_string(), font, lines, words, song: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn any_font() -> Option<VectorFont> {
        VectorFont::default_font(&system_fonts())
    }

    #[test]
    fn lays_out_text_as_closed_outlines() {
        let Some(font) = any_font() else {
            eprintln!("no system font found, skipping");
            return;
        };
        let shape = font.layout_line("HALLO");
        assert!(shape.width > 2.0 && shape.width < 5.0, "width {}", shape.width);
        // H, A (outer + counter), L, L, O (outer + counter): at least 7 contours.
        assert!(shape.contours.len() >= 7, "{} contours", shape.contours.len());
        // Five letters that together cover every contour once.
        assert_eq!(shape.glyphs.len(), 5);
        assert_eq!(shape.glyphs.iter().map(|g| g.len()).sum::<usize>(), shape.contours.len());
        for c in &shape.contours {
            assert!(d(c[0], *c.last().unwrap()) < 1e-4, "glyph outlines must be closed");
        }
    }

    #[test]
    fn splits_lines_and_words() {
        let Some(font) = any_font() else { return };
        let t = TextLayouts::new("FROHE\nWEIHNACHTEN", Some(font));
        assert_eq!(t.lines.len(), 2);
        assert_eq!(t.words.len(), 2);
    }
}
