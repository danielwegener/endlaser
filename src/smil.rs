//! Bakes declarative SVG animation (SMIL) into a fixed sequence of static
//! SVG documents, one per frame. This is SVG's "secure animated mode": only
//! `<animate>`, `<animateTransform>`, `<animateMotion>` and `<set>` with
//! fixed timing are evaluated. Nothing in the document is executed; scripts,
//! event-driven timing and CSS animations are ignored with a warning.
//!
//! The baking works on the source text: for every sample time the animated
//! attribute values are computed and spliced into a copy of the document,
//! which then goes through the normal static importer.

use std::collections::HashMap;
use std::ops::Range;
use std::str::FromStr;

use usvg::roxmltree::{Document, Node, NodeId, ParsingOptions};

/// Longest loop that is baked, in seconds.
pub const MAX_LOOP_SECONDS: f64 = 20.0;
/// Most animation elements evaluated in one document.
pub const MAX_ANIMATIONS: usize = 500;
/// Upper bound for frames × document size, so baking stays quick.
const WORK_BYTES: usize = 64 * 1024 * 1024;

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const XLINK_NS: &str = "http://www.w3.org/1999/xlink";

/// Properties that CSS can set too. Animated values for these are written
/// into the `style` attribute so they win over stylesheets.
const STYLE_PROPS: &[&str] = &[
    "fill",
    "stroke",
    "color",
    "opacity",
    "fill-opacity",
    "stroke-opacity",
    "stroke-width",
    "visibility",
    "display",
    "stop-color",
    "stop-opacity",
];
const COLOR_PROPS: &[&str] = &["fill", "stroke", "color", "stop-color"];

/// The result of baking one document.
#[derive(Debug, Default)]
pub struct Baked {
    /// One static SVG document per frame; empty if there is nothing to bake.
    pub documents: Vec<String>,
    /// Frame rate at which the documents loop seamlessly.
    pub fps: f32,
    /// Notes for the user, in German.
    pub warnings: Vec<String>,
}

/// True if the text looks like it contains SMIL animation elements.
pub fn mentions_animation(text: &[u8]) -> bool {
    let has = |needle: &[u8]| text.windows(needle.len()).any(|w| w == needle);
    has(b"<animate") || has(b"<set")
}

/// Bakes the document's animations into at most `max_frames` documents.
pub fn bake(text: &str, fps: f32, max_frames: usize) -> Baked {
    let fps = if fps.is_finite() && fps > 0.0 { fps } else { 12.0 };
    let mut out = Baked { documents: Vec::new(), fps, warnings: Vec::new() };
    let options = ParsingOptions { allow_dtd: true, ..Default::default() };
    // A broken document is reported by the static importer.
    let Ok(doc) = Document::parse_with_options(text, options) else { return out };

    let mut nodes = Vec::new();
    for node in doc.descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(SVG_NS)) {
        match node.tag_name().name() {
            "animate" | "animateColor" | "animateTransform" | "animateMotion" | "set" => nodes.push(node),
            "script" => warn(&mut out.warnings, "Skripte im SVG werden nicht ausgeführt.".into()),
            "style" => {
                let css: String = node.children().filter_map(|c| c.text()).collect();
                if css.contains("@keyframes") {
                    warn(&mut out.warnings, "CSS-Animationen werden nicht abgespielt.".into());
                }
            }
            _ => {}
        }
    }
    if nodes.is_empty() {
        return out;
    }
    if text.contains("<!ENTITY") {
        warn(&mut out.warnings, "Das SVG nutzt XML-Entities; seine Animationen werden nicht abgespielt.".into());
        return out;
    }
    if nodes.len() > MAX_ANIMATIONS {
        warn(&mut out.warnings, format!("Nur die ersten {MAX_ANIMATIONS} von {} Animationen werden abgespielt.", nodes.len()));
        nodes.truncate(MAX_ANIMATIONS);
    }

    let ids: HashMap<&str, NodeId> =
        doc.descendants().filter(|n| n.is_element()).filter_map(|n| n.attribute("id").map(|id| (id, n.id()))).collect();
    let mut anims = Vec::new();
    for node in &nodes {
        match Anim::parse(*node, &doc, &ids, &mut out.warnings) {
            Ok(anim) => anims.push(anim),
            Err(reason) => warn(&mut out.warnings, format!("Animation ignoriert: {reason}.")),
        }
    }
    if anims.is_empty() {
        return out;
    }

    let (start, length) = loop_window(&anims, &mut out.warnings);
    if length <= 0.0 {
        out.documents.push(render(text, &doc, &anims, start));
        return out;
    }
    let wanted = ((length * fps as f64).round() as usize).max(1);
    let budget = (WORK_BYTES / text.len().max(1)).max(1);
    let count = wanted.min(max_frames.max(1)).min(budget);
    if count < wanted {
        warn(&mut out.warnings, format!("Die Animation wird gröber abgetastet ({count} statt {wanted} Bilder)."));
    }
    out.fps = (count as f64 / length) as f32;
    out.documents = (0..count).map(|i| render(text, &doc, &anims, start + length * i as f64 / count as f64)).collect();
    out
}

fn warn(warnings: &mut Vec<String>, message: String) {
    if !warnings.contains(&message) {
        warnings.push(message);
    }
}

/// Start time and length of the baked loop. With endlessly repeating
/// animations this is their common period once everything has started;
/// otherwise the animations play once from the beginning.
fn loop_window(anims: &[Anim], warnings: &mut Vec<String>) -> (f64, f64) {
    let periods: Vec<u64> = anims
        .iter()
        .filter(|a| a.active.is_infinite())
        .filter_map(|a| a.dur)
        .map(|d| (d * 1000.0).round().max(1.0) as u64)
        .collect();
    let settled = anims.iter().map(|a| if a.active.is_infinite() { a.begin } else { a.begin + a.active }).fold(0.0, f64::max);
    let cap = MAX_LOOP_SECONDS;
    if periods.is_empty() {
        if settled > cap {
            warn(warnings, format!("Die Animation ist länger als {cap:.0} s und wird abgeschnitten."));
        }
        return (0.0, settled.min(cap));
    }
    let cap_ms = (cap * 1000.0) as u64;
    let mut common = 1u64;
    for &p in &periods {
        common = lcm(common, p);
        if common > cap_ms {
            break;
        }
    }
    if common > cap_ms {
        let longest = periods.iter().copied().max().unwrap_or(1).min(cap_ms);
        warn(warnings, "Die Animationen haben keine kurze gemeinsame Periode; die Schleife hat einen Sprung.".into());
        return (settled, longest as f64 / 1000.0);
    }
    (settled, common as f64 / 1000.0)
}

fn lcm(a: u64, b: u64) -> u64 {
    let gcd = |mut a: u64, mut b: u64| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    a / gcd(a, b) * b
}

// --- The animation model -------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
enum TransformType {
    Translate,
    Scale,
    Rotate,
    SkewX,
    SkewY,
}

enum Kind {
    /// A plain attribute or CSS property.
    Attr { name: String, values: Vec<Value>, base: Option<Value> },
    Transform { ty: TransformType, values: Vec<Vec<f64>> },
    /// Movement along a polyline, by arc length.
    Motion { points: Vec<(f64, f64)> },
}

struct Anim {
    target: NodeId,
    kind: Kind,
    begin: f64,
    /// Length of one iteration; `None` for a `<set>` without `dur`.
    dur: Option<f64>,
    /// How long the animation runs in total; may be infinite.
    active: f64,
    freeze: bool,
    additive: bool,
    discrete: bool,
    key_times: Option<Vec<f64>>,
    key_splines: Option<Vec<[f64; 4]>>,
}

impl Anim {
    fn parse(node: Node, doc: &Document, ids: &HashMap<&str, NodeId>, warnings: &mut Vec<String>) -> Result<Self, String> {
        let tag = node.tag_name().name();
        let lookup = |n: Node| {
            let href = n.attribute("href").or_else(|| n.attribute((XLINK_NS, "href")))?;
            Some(href.strip_prefix('#').and_then(|id| ids.get(id)).and_then(|id| doc.get_node(*id)))
        };
        let target = match lookup(node) {
            Some(found) => found.ok_or("das Ziel wurde nicht gefunden")?,
            None => node.parent_element().ok_or("ohne Ziel")?,
        };

        // Timing. Only fixed offsets are supported.
        let begin = match node.attribute("begin") {
            None => 0.0,
            Some(list) => list.split(';').find_map(parse_offset).ok_or("der Start hängt von einem Ereignis ab")?,
        };
        let end = match node.attribute("end") {
            None => None,
            Some(list) => Some(list.split(';').find_map(parse_offset).ok_or("das Ende hängt von einem Ereignis ab")?),
        };
        let dur = node.attribute("dur").and_then(parse_clock);
        if dur.is_none() && tag != "set" {
            return Err("ohne feste Dauer".into());
        }
        if dur.is_some_and(|d| d < 0.001) {
            return Err("die Dauer ist zu kurz".into());
        }
        let endless = |name: &str| node.attribute(name).is_some_and(|v| v.trim() == "indefinite");
        let repeat_count = node.attribute("repeatCount").and_then(|v| v.trim().parse::<f64>().ok()).filter(|c| *c > 0.0 && c.is_finite());
        let repeat_dur = node.attribute("repeatDur").and_then(parse_clock);
        let mut active = match dur {
            None => f64::INFINITY,
            Some(d) => {
                let by_count = if endless("repeatCount") { Some(f64::INFINITY) } else { repeat_count.map(|c| c * d) };
                let by_dur = if endless("repeatDur") { Some(f64::INFINITY) } else { repeat_dur };
                match (by_count, by_dur) {
                    (None, None) => d,
                    (a, b) => a.unwrap_or(f64::INFINITY).min(b.unwrap_or(f64::INFINITY)),
                }
            }
        };
        if let Some(end) = end {
            active = active.min(end - begin);
        }
        if active <= 0.0 {
            return Err("sie endet vor ihrem Start".into());
        }

        let list = |name: &str| -> Vec<&str> {
            node.attribute(name).map(|v| v.split(';').map(str::trim).filter(|s| !s.is_empty()).collect()).unwrap_or_default()
        };
        let single = |name: &str| node.attribute(name).map(str::trim).filter(|s| !s.is_empty());
        let (from, to, by) = (single("from"), single("to"), single("by"));
        let mut additive = node.attribute("additive").is_some_and(|v| v.trim() == "sum");
        let calc_mode = node.attribute("calcMode").map(str::trim).unwrap_or("");
        if node.attribute("accumulate").is_some_and(|v| v.trim() == "sum") {
            warn(warnings, "Aufsummieren über Wiederholungen (accumulate) wird ignoriert.".into());
        }
        if node.attribute("keyPoints").is_some() {
            warn(warnings, "keyPoints bei animateMotion wird ignoriert.".into());
        }

        let kind = match tag {
            "animateMotion" => {
                if node.attribute("rotate").is_some_and(|r| r.trim() != "0") {
                    warn(warnings, "Die Drehung entlang des Pfads (rotate) wird ignoriert.".into());
                }
                let mpath = node.children().find(|c| c.is_element() && c.tag_name().name() == "mpath").and_then(|m| lookup(m).flatten());
                let path = node.attribute("path").or_else(|| mpath.and_then(|p| p.attribute("d")));
                let pair = |s: &str| {
                    let n = numbers(s);
                    (n.len() >= 2).then(|| (n[0], n[1]))
                };
                let points: Vec<(f64, f64)> = if let Some(d) = path {
                    flatten_path(d)
                } else if !list("values").is_empty() {
                    list("values").into_iter().filter_map(pair).collect()
                } else {
                    let start = from.and_then(pair).unwrap_or((0.0, 0.0));
                    match (to.and_then(pair), by.and_then(pair)) {
                        (Some(to), _) => vec![start, to],
                        (None, Some(by)) => vec![start, (start.0 + by.0, start.1 + by.1)],
                        (None, None) => Vec::new(),
                    }
                };
                if points.is_empty() {
                    return Err("ohne Bewegungspfad".into());
                }
                Kind::Motion { points }
            }
            "animateTransform" => {
                let ty = match node.attribute("type").map(str::trim).unwrap_or("translate") {
                    "translate" => TransformType::Translate,
                    "scale" => TransformType::Scale,
                    "rotate" => TransformType::Rotate,
                    "skewX" => TransformType::SkewX,
                    "skewY" => TransformType::SkewY,
                    other => return Err(format!("unbekannte Transformation „{other}“")),
                };
                let parse = |s: &str| canonical(ty, &numbers(s));
                let rest = if ty == TransformType::Scale { 1.0 } else { 0.0 };
                let identity = canonical(ty, &[rest]).unwrap_or_default();
                let values: Vec<Vec<f64>> = if !list("values").is_empty() {
                    list("values").into_iter().filter_map(parse).collect()
                } else {
                    match (from.and_then(parse), to.and_then(parse), by.and_then(parse)) {
                        (Some(from), Some(to), _) => vec![from, to],
                        (Some(from), None, Some(by)) => {
                            let sum = from.iter().zip(&by).map(|(a, b)| a + b).collect();
                            vec![from, sum]
                        }
                        (None, Some(to), _) => vec![identity, to],
                        (None, None, Some(by)) => {
                            additive = true;
                            vec![canonical(ty, &[0.0]).unwrap_or_default(), by]
                        }
                        _ => Vec::new(),
                    }
                };
                if values.is_empty() {
                    return Err("ohne gültige Werte".into());
                }
                Kind::Transform { ty, values }
            }
            _ => {
                let name = node.attribute("attributeName").map(str::trim).unwrap_or("");
                // Event handlers, links and ids are not animatable.
                let fixed = name.starts_with("on") || matches!(name, "style" | "href" | "id" | "class");
                // The name is written into the frame's text, so only plain
                // attribute names pass.
                let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
                if name.is_empty() || !plain || fixed {
                    return Err(format!("das Attribut „{name}“ wird nicht unterstützt"));
                }
                let color = COLOR_PROPS.contains(&name);
                let parse = |s: &str| Value::parse(s, color);
                let base = base_value(target, name).map(|s| parse(&s));
                let values: Vec<Value> = if tag == "set" {
                    to.map(parse).into_iter().collect()
                } else if !list("values").is_empty() {
                    list("values").into_iter().map(parse).collect()
                } else {
                    match (from.map(parse), to.map(parse), by.map(parse)) {
                        (Some(from), Some(to), _) => vec![from, to],
                        (Some(from), None, Some(by)) => {
                            let sum = from.combine(&by, |a, b| a + b).unwrap_or(by);
                            vec![from, sum]
                        }
                        (None, Some(to), _) => base.clone().into_iter().chain([to]).collect(),
                        (None, None, Some(by)) => {
                            additive = true;
                            vec![by.combine(&by, |_, _| 0.0).unwrap_or_else(|| by.clone()), by]
                        }
                        _ => Vec::new(),
                    }
                };
                if values.is_empty() {
                    return Err("ohne Werte".into());
                }
                Kind::Attr { name: name.to_string(), values, base }
            }
        };

        let count = match &kind {
            Kind::Attr { values, .. } => values.len(),
            Kind::Transform { values, .. } => values.len(),
            Kind::Motion { .. } => 0,
        };
        let key_times = node.attribute("keyTimes").map(|v| numbers(&v.replace(';', " "))).filter(|k| {
            k.len() == count && count > 1 && k[0] == 0.0 && k.windows(2).all(|w| w[0] <= w[1]) && k[count - 1] <= 1.0
        });
        let key_splines = (calc_mode == "spline")
            .then(|| node.attribute("keySplines"))
            .flatten()
            .map(|v| v.split(';').map(numbers).filter(|n| !n.is_empty()).collect::<Vec<_>>())
            .filter(|s| count > 1 && s.len() == count - 1 && s.iter().all(|n| n.len() == 4 && n.iter().all(|x| (0.0..=1.0).contains(x))))
            .map(|s| s.iter().map(|n| [n[0], n[1], n[2], n[3]]).collect());

        Ok(Self {
            target: target.id(),
            kind,
            begin,
            dur,
            active,
            freeze: node.attribute("fill").is_some_and(|v| v.trim() == "freeze"),
            additive,
            discrete: tag == "set" || calc_mode == "discrete",
            key_times,
            key_splines,
        })
    }

    /// Progress through one iteration (0..=1) at document time `t`, or
    /// `None` while the animation has no effect.
    fn progress(&self, t: f64) -> Option<f64> {
        let local = t - self.begin;
        if local < 0.0 {
            return None;
        }
        let Some(dur) = self.dur else {
            return (local < self.active || self.freeze).then_some(0.0);
        };
        if local < self.active {
            return Some(local % dur / dur);
        }
        if !self.freeze {
            return None;
        }
        // Frozen: hold the value at the end of the active time.
        let rest = self.active - (self.active / dur).round() * dur;
        Some(if rest.abs() < 1e-6 { 1.0 } else { self.active % dur / dur })
    }

    /// Index of the value reached and the fraction of the way to the next.
    fn locate(&self, count: usize, p: f64) -> (usize, f64) {
        if count < 2 {
            return (0, 0.0);
        }
        if self.discrete {
            let i = match &self.key_times {
                Some(k) => k.iter().rposition(|&k| k <= p).unwrap_or(0),
                None => (p * count as f64) as usize,
            };
            return (i.min(count - 1), 0.0);
        }
        let (i, f) = match &self.key_times {
            Some(k) if k[count - 1] == 1.0 => {
                let i = k.iter().rposition(|&k| k <= p).unwrap_or(0).min(count - 2);
                let span = k[i + 1] - k[i];
                (i, if span > 0.0 { ((p - k[i]) / span).clamp(0.0, 1.0) } else { 1.0 })
            }
            _ => {
                let x = (p * (count - 1) as f64).min((count - 1) as f64);
                let i = (x as usize).min(count - 2);
                (i, x - i as f64)
            }
        };
        match &self.key_splines {
            Some(s) => (i, ease(s[i], f)),
            None => (i, f),
        }
    }
}

/// The value an attribute has without animation: from `style`, else from
/// the attribute itself.
fn base_value(target: Node, name: &str) -> Option<String> {
    if STYLE_PROPS.contains(&name) {
        let from_style = target.attribute("style").and_then(|style| {
            style.split(';').filter_map(|d| d.split_once(':')).filter(|(p, _)| p.trim() == name).map(|(_, v)| v.trim().to_string()).next_back()
        });
        if from_style.is_some() {
            return from_style;
        }
    }
    target.attribute(name).map(|v| v.trim().to_string())
}

// --- Values --------------------------------------------------------------

/// An attribute value in a form that can be interpolated.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Color([f64; 3]),
    /// Numbers with the text between them: `texts[0] nums[0] texts[1] …`.
    /// Covers plain numbers, lengths, point lists and path data.
    Numbers { nums: Vec<f64>, texts: Vec<String> },
    /// Anything else; switches without interpolation.
    Raw(String),
}

impl Value {
    fn parse(s: &str, color: bool) -> Self {
        let s = s.trim();
        if color {
            return match usvg_color(s) {
                Some(c) => Value::Color(c),
                None => Value::Raw(s.to_string()),
            };
        }
        if s.contains('#') || s.contains('(') {
            return Value::Raw(s.to_string());
        }
        let (nums, texts) = tokenize(s);
        if nums.is_empty() { Value::Raw(s.to_string()) } else { Value::Numbers { nums, texts } }
    }

    /// Combines two values number by number, if they have the same shape.
    fn combine(&self, other: &Value, f: impl Fn(f64, f64) -> f64) -> Option<Value> {
        match (self, other) {
            (Value::Color(a), Value::Color(b)) => Some(Value::Color([f(a[0], b[0]), f(a[1], b[1]), f(a[2], b[2])])),
            (Value::Numbers { nums: a, texts: ta }, Value::Numbers { nums: b, texts: tb }) => {
                let shape = |t: &[String]| t.iter().map(|s| s.replace([' ', ',', '\t', '\n', '\r'], "")).collect::<Vec<_>>();
                (a.len() == b.len() && shape(ta) == shape(tb))
                    .then(|| Value::Numbers { nums: a.iter().zip(b).map(|(a, b)| f(*a, *b)).collect(), texts: ta.clone() })
            }
            _ => None,
        }
    }

    fn render(&self) -> String {
        match self {
            Value::Color(c) => {
                let byte = |x: f64| x.round().clamp(0.0, 255.0) as u8;
                format!("#{:02x}{:02x}{:02x}", byte(c[0]), byte(c[1]), byte(c[2]))
            }
            Value::Numbers { nums, texts } => {
                let mut out = String::new();
                for (i, n) in nums.iter().enumerate() {
                    // Keep neighbouring numbers apart ("10-5" has no separator).
                    out.push_str(if texts[i].is_empty() && i > 0 { " " } else { &texts[i] });
                    out.push_str(&number(*n));
                }
                out.push_str(&texts[nums.len()]);
                out
            }
            Value::Raw(s) => s.clone(),
        }
    }
}

fn usvg_color(s: &str) -> Option<[f64; 3]> {
    let c = svgtypes::Color::from_str(s).ok()?;
    Some([c.red as f64, c.green as f64, c.blue as f64])
}

fn number(x: f64) -> String {
    let x = if x.is_finite() { (x * 1e4).round() / 1e4 } else { 0.0 };
    format!("{}", if x == 0.0 { 0.0 } else { x })
}

/// Splits text into numbers and the text around them.
fn tokenize(s: &str) -> (Vec<f64>, Vec<String>) {
    let b = s.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let (mut nums, mut texts, mut text_start, mut i) = (Vec::new(), Vec::new(), 0, 0);
    while i < b.len() {
        let mut j = i;
        if matches!(b[j], b'+' | b'-') {
            j += 1;
        }
        if !(digit(j) || (b.get(j) == Some(&b'.') && digit(j + 1))) {
            i += 1;
            continue;
        }
        while digit(j) {
            j += 1;
        }
        if b.get(j) == Some(&b'.') {
            j += 1;
            while digit(j) {
                j += 1;
            }
        }
        if matches!(b.get(j), Some(b'e' | b'E')) {
            let k = if matches!(b.get(j + 1), Some(b'+' | b'-')) { j + 2 } else { j + 1 };
            if digit(k) {
                j = k;
                while digit(j) {
                    j += 1;
                }
            }
        }
        match s[i..j].parse::<f64>() {
            Ok(n) if n.is_finite() => {
                texts.push(s[text_start..i].to_string());
                nums.push(n);
                text_start = j;
            }
            _ => {}
        }
        i = j;
    }
    texts.push(s[text_start..].to_string());
    (nums, texts)
}

fn numbers(s: &str) -> Vec<f64> {
    tokenize(s).0
}

/// Pads a transform's numbers to its full form: translate x y, scale x y,
/// rotate angle cx cy, skew angle.
fn canonical(ty: TransformType, n: &[f64]) -> Option<Vec<f64>> {
    let first = *n.first()?;
    Some(match ty {
        TransformType::Translate => vec![first, n.get(1).copied().unwrap_or(0.0)],
        TransformType::Scale => vec![first, n.get(1).copied().unwrap_or(first)],
        TransformType::Rotate => vec![first, n.get(1).copied().unwrap_or(0.0), n.get(2).copied().unwrap_or(0.0)],
        TransformType::SkewX | TransformType::SkewY => vec![first],
    })
}

fn transform_text(ty: TransformType, n: &[f64]) -> String {
    let name = match ty {
        TransformType::Translate => "translate",
        TransformType::Scale => "scale",
        TransformType::Rotate => "rotate",
        TransformType::SkewX => "skewX",
        TransformType::SkewY => "skewY",
    };
    format!("{name}({})", n.iter().map(|x| number(*x)).collect::<Vec<_>>().join(" "))
}

/// A clock value such as `2s`, `500ms`, `1.5`, `01:30` or `0:01:30.5`.
/// `indefinite` and anything else give `None`.
fn parse_clock(s: &str) -> Option<f64> {
    let s = s.trim();
    let seconds = if s.contains(':') {
        let parts: Vec<f64> = s.split(':').map(|p| p.trim().parse::<f64>().ok()).collect::<Option<_>>()?;
        match parts[..] {
            [m, s] => m * 60.0 + s,
            [h, m, s] => h * 3600.0 + m * 60.0 + s,
            _ => return None,
        }
    } else {
        let (value, factor) = if let Some(v) = s.strip_suffix("ms") {
            (v, 0.001)
        } else if let Some(v) = s.strip_suffix("min") {
            (v, 60.0)
        } else if let Some(v) = s.strip_suffix('h') {
            (v, 3600.0)
        } else {
            (s.strip_suffix('s').unwrap_or(s), 1.0)
        };
        value.trim().parse::<f64>().ok()? * factor
    };
    (seconds.is_finite() && (0.0..=1e6).contains(&seconds)).then_some(seconds)
}

/// A begin or end offset: a clock value with an optional sign.
fn parse_offset(s: &str) -> Option<f64> {
    let s = s.trim();
    match s.strip_prefix('-') {
        Some(rest) => parse_clock(rest).map(|v| -v),
        None => parse_clock(s.strip_prefix('+').unwrap_or(s)),
    }
}

/// Cubic Bézier easing as used by `keySplines`.
fn ease(spline: [f64; 4], x: f64) -> f64 {
    let [x1, y1, x2, y2] = spline;
    let bezier = |a: f64, b: f64, t: f64| 3.0 * a * t * (1.0 - t).powi(2) + 3.0 * b * t * t * (1.0 - t) + t.powi(3);
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..30 {
        let mid = (lo + hi) / 2.0;
        if bezier(x1, x2, mid) < x { lo = mid } else { hi = mid }
    }
    bezier(y1, y2, (lo + hi) / 2.0)
}

/// Flattens path data to a polyline for `animateMotion`.
fn flatten_path(d: &str) -> Vec<(f64, f64)> {
    use svgtypes::SimplePathSegment as Seg;
    const STEPS: usize = 16;
    let mut points: Vec<(f64, f64)> = Vec::new();
    let mut start = (0.0, 0.0);
    for segment in svgtypes::SimplifyingPathParser::from(d).map_while(Result::ok) {
        let last = points.last().copied().unwrap_or((0.0, 0.0));
        match segment {
            Seg::MoveTo { x, y } => {
                start = (x, y);
                points.push((x, y));
            }
            Seg::LineTo { x, y } => points.push((x, y)),
            Seg::Quadratic { x1, y1, x, y } => {
                for i in 1..=STEPS {
                    let t = i as f64 / STEPS as f64;
                    let u = 1.0 - t;
                    points.push((u * u * last.0 + 2.0 * u * t * x1 + t * t * x, u * u * last.1 + 2.0 * u * t * y1 + t * t * y));
                }
            }
            Seg::CurveTo { x1, y1, x2, y2, x, y } => {
                for i in 1..=STEPS {
                    let t = i as f64 / STEPS as f64;
                    let u = 1.0 - t;
                    let (a, b, c, e) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    points.push((a * last.0 + b * x1 + c * x2 + e * x, a * last.1 + b * y1 + c * y2 + e * y));
                }
            }
            Seg::ClosePath => points.push(start),
        }
    }
    points
}

/// The point at fraction `p` of a polyline's length.
fn along(points: &[(f64, f64)], p: f64) -> (f64, f64) {
    let len = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let total: f64 = points.windows(2).map(|w| len(w[0], w[1])).sum();
    let mut left = total * p.clamp(0.0, 1.0);
    for w in points.windows(2) {
        let l = len(w[0], w[1]);
        if left <= l && l > 0.0 {
            let t = left / l;
            return (w[0].0 + (w[1].0 - w[0].0) * t, w[0].1 + (w[1].1 - w[0].1) * t);
        }
        left -= l;
    }
    *points.last().unwrap_or(&(0.0, 0.0))
}

// --- Writing a frame -----------------------------------------------------

/// What the animations do to one element at one moment.
#[derive(Default)]
struct Change {
    attrs: Vec<(String, String)>,
    styles: Vec<(String, String)>,
    /// The transform list, once an animation touches it.
    transform: Option<Vec<String>>,
}

fn set(list: &mut Vec<(String, String)>, name: &str, value: String) {
    match list.iter_mut().find(|(n, _)| n == name) {
        Some(entry) => entry.1 = value,
        None => list.push((name.to_string(), value)),
    }
}

/// The document as it looks at time `t`, as static SVG text.
fn render(text: &str, doc: &Document, anims: &[Anim], t: f64) -> String {
    let mut changes: Vec<(NodeId, Change)> = Vec::new();
    for anim in anims {
        let Some(p) = anim.progress(t) else { continue };
        let Some(target) = doc.get_node(anim.target) else { continue };
        let idx = match changes.iter().position(|(id, _)| *id == anim.target) {
            Some(idx) => idx,
            None => {
                changes.push((anim.target, Change::default()));
                changes.len() - 1
            }
        };
        let change = &mut changes[idx].1;
        let push_transform = |change: &mut Change, text: String, additive: bool| {
            let base = || target.attribute("transform").map(|t| vec![t.to_string()]).unwrap_or_default();
            let list = change.transform.get_or_insert_with(base);
            if !additive {
                list.clear();
            }
            list.push(text);
        };
        match &anim.kind {
            Kind::Attr { name, values, base } => {
                let (i, f) = anim.locate(values.len(), p);
                let mut value = if f <= 0.0 {
                    values[i].clone()
                } else {
                    // Values that cannot be blended switch half way.
                    values[i].combine(&values[i + 1], |a, b| a + (b - a) * f).unwrap_or_else(|| values[if f < 0.5 { i } else { i + 1 }].clone())
                };
                if anim.additive
                    && let Some(sum) = base.as_ref().and_then(|b| b.combine(&value, |a, b| a + b)) {
                        value = sum;
                    }
                let list = if STYLE_PROPS.contains(&name.as_str()) { &mut change.styles } else { &mut change.attrs };
                set(list, name, value.render());
            }
            Kind::Transform { ty, values } => {
                let (i, f) = anim.locate(values.len(), p);
                let value: Vec<f64> = match values.get(i + 1) {
                    Some(next) if f > 0.0 => values[i].iter().zip(next).map(|(a, b)| a + (b - a) * f).collect(),
                    _ => values[i].clone(),
                };
                push_transform(change, transform_text(*ty, &value), anim.additive);
            }
            Kind::Motion { points } => {
                let (x, y) = if anim.discrete {
                    points[((p * points.len() as f64) as usize).min(points.len() - 1)]
                } else {
                    along(points, p)
                };
                // Motion always adds to the element's own transform.
                push_transform(change, transform_text(TransformType::Translate, &[x, y]), true);
            }
        }
    }

    // Turn the changes into text edits.
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for (id, mut change) in changes {
        let Some(node) = doc.get_node(id) else { continue };
        if let Some(list) = change.transform.take() {
            set(&mut change.attrs, "transform", list.join(" "));
        }
        let find = |name: &str| node.attributes().find(|a| a.namespace().is_none() && a.name() == name);
        let mut added = String::new();
        for (name, value) in &change.attrs {
            match find(name) {
                Some(attr) => edits.push((attr.range_value(), escape(value))),
                None => added.push_str(&format!(" {name}=\"{}\"", escape(value))),
            }
        }
        if !change.styles.is_empty() {
            let declarations = escape(&change.styles.iter().map(|(p, v)| format!("{p}:{v}")).collect::<Vec<_>>().join(";"));
            match find("style") {
                Some(attr) => {
                    let range = attr.range_value();
                    let old = text.get(range.clone()).unwrap_or("");
                    edits.push((range, format!("{old};{declarations}")));
                }
                None => added.push_str(&format!(" style=\"{declarations}\"")),
            }
        }
        if !added.is_empty() {
            // Insert new attributes right after the tag name.
            let start = node.range().start + 1;
            let name_len = text[start..].find(|c: char| c.is_whitespace() || c == '/' || c == '>').unwrap_or(0);
            edits.push((start + name_len..start + name_len, added));
        }
    }
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut out = String::with_capacity(text.len() + 256);
    let mut pos = 0;
    for (range, replacement) in edits {
        if range.start < pos || range.end > text.len() || !text.is_char_boundary(range.start) || !text.is_char_boundary(range.end) {
            continue;
        }
        out.push_str(&text[pos..range.start]);
        out.push_str(&replacement);
        pos = range.end;
    }
    out.push_str(&text[pos..]);
    out
}

fn escape(value: &str) -> String {
    value.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;").replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 100 100">{body}</svg>"#)
    }

    /// The value of `attr` on the first element with that attribute, in
    /// every baked frame.
    fn track(body: &str, attr: &str, fps: f32) -> (Vec<String>, Baked) {
        let baked = bake(&svg(body), fps, 600);
        let values = baked
            .documents
            .iter()
            .map(|text| {
                let doc = Document::parse(text).expect("baked frames are valid XML");
                doc.descendants().find_map(|n| n.attribute(attr).map(str::to_string)).unwrap_or_default()
            })
            .collect();
        (values, baked)
    }

    fn floats(values: &[String]) -> Vec<f64> {
        values.iter().map(|v| v.parse().unwrap()).collect()
    }

    #[test]
    fn a_plain_document_is_not_baked() {
        let baked = bake(&svg(r#"<rect width="10" height="10"/>"#), 12.0, 600);
        assert!(baked.documents.is_empty() && baked.warnings.is_empty());
    }

    #[test]
    fn a_number_is_interpolated_over_one_loop() {
        let (r, baked) = track(r#"<circle cx="50" cy="50" r="10"><animate attributeName="r" from="10" to="20" dur="1s" repeatCount="indefinite"/></circle>"#, "r", 12.0);
        let r = floats(&r);
        assert_eq!(r.len(), 12);
        assert_eq!(baked.fps, 12.0);
        assert!((r[0] - 10.0).abs() < 1e-3 && (r[6] - 15.0).abs() < 1e-3 && (r[11] - 19.1667).abs() < 1e-3, "{r:?}");
    }

    #[test]
    fn values_and_key_times_shape_the_curve() {
        let (x, _) = track(
            r#"<rect width="5" height="5"><animate attributeName="x" values="0;100;0" keyTimes="0;0.25;1" dur="2s" repeatCount="indefinite"/></rect>"#,
            "x",
            12.0,
        );
        let x = floats(&x);
        assert_eq!(x.len(), 24);
        assert!((x[3] - 50.0).abs() < 1e-3, "half way up at 0.25 s: {}", x[3]);
        assert!((x[6] - 100.0).abs() < 1e-3, "peak at 0.5 s: {}", x[6]);
        assert!((x[15] - 50.0).abs() < 1e-3, "half way down at 1.25 s: {}", x[15]);
    }

    #[test]
    fn odd_attribute_names_are_refused() {
        let doc = svg(r#"<rect width="5" height="5"><animate attributeName='x" onload="alert(1)' from="0" to="9" dur="1s" repeatCount="indefinite"/></rect>"#);
        let baked = bake(&doc, 12.0, 600);
        assert!(baked.documents.is_empty());
        assert!(!baked.warnings.is_empty());
    }

    #[test]
    fn discrete_mode_and_set_jump() {
        let (x, _) = track(
            r#"<rect width="5" height="5"><animate attributeName="x" values="0;10;20" calcMode="discrete" dur="3s" repeatCount="indefinite"/></rect>"#,
            "x",
            2.0,
        );
        assert_eq!(floats(&x), [0.0, 0.0, 10.0, 10.0, 20.0, 20.0]);
        // A set without dur stays; the baked loop is its settled state.
        let (v, baked) = track(r#"<rect width="5" height="5" visibility="hidden"><set attributeName="visibility" to="visible" begin="1s" dur="1s"/></rect>"#, "style", 2.0);
        assert_eq!(baked.documents.len(), 4);
        assert_eq!(v, ["", "", "visibility:visible", "visibility:visible"]);
    }

    #[test]
    fn begin_offsets_and_freeze_are_honoured() {
        let body = |fill: &str| format!(r#"<rect x="5" width="5" height="5"><animate attributeName="x" from="10" to="20" begin="1s" dur="1s" fill="{fill}"/></rect><rect width="1" height="1"><set attributeName="y" to="1" begin="3s" dur="1s"/></rect>"#);
        // Plays once: 4 s at 2 fps. Before the start the static value shows.
        let (frozen, _) = track(&body("freeze"), "x", 2.0);
        assert_eq!(floats(&frozen), [5.0, 5.0, 10.0, 15.0, 20.0, 20.0, 20.0, 20.0]);
        let (removed, _) = track(&body("remove"), "x", 2.0);
        assert_eq!(floats(&removed), [5.0, 5.0, 10.0, 15.0, 5.0, 5.0, 5.0, 5.0]);
    }

    #[test]
    fn the_loop_is_the_common_period() {
        let (_, baked) = track(
            r#"<circle r="5"><animate attributeName="r" from="5" to="9" dur="1s" repeatCount="indefinite"/><animate attributeName="cx" from="0" to="9" dur="1.5s" repeatCount="indefinite"/></circle>"#,
            "r",
            12.0,
        );
        assert_eq!(baked.documents.len(), 36, "3 s at 12 fps");
        assert!(baked.warnings.is_empty());
    }

    #[test]
    fn staggered_starts_loop_once_all_are_running() {
        let (r, _) = track(
            r#"<circle r="1"><animate attributeName="r" from="0" to="10" begin="0.5s" dur="1s" repeatCount="indefinite"/></circle>"#,
            "r",
            4.0,
        );
        assert_eq!(floats(&r), [0.0, 2.5, 5.0, 7.5]);
    }

    #[test]
    fn transforms_are_animated_and_added() {
        let (t, _) = track(
            r#"<g transform="translate(5 5)"><animateTransform attributeName="transform" type="rotate" from="0 50 50" to="360 50 50" dur="4s" repeatCount="indefinite" additive="sum"/></g>"#,
            "transform",
            1.0,
        );
        assert_eq!(t, ["translate(5 5) rotate(0 50 50)", "translate(5 5) rotate(90 50 50)", "translate(5 5) rotate(180 50 50)", "translate(5 5) rotate(270 50 50)"]);
        let (t, _) = track(
            r#"<g transform="translate(5 5)"><animateTransform attributeName="transform" type="scale" values="1;2" dur="2s" repeatCount="indefinite"/></g>"#,
            "transform",
            1.0,
        );
        assert_eq!(t, ["scale(1 1)", "scale(1.5 1.5)"], "without additive the transform is replaced");
    }

    #[test]
    fn motion_follows_a_path_by_length() {
        let (t, _) = track(
            r##"<path id="way" d="M0 0 L30 0 L30 10" fill="none"/><circle id="dot" r="2"/><animateMotion xlink:href="#dot" dur="4s" repeatCount="indefinite"><mpath xlink:href="#way"/></animateMotion>"##,
            "transform",
            1.0,
        );
        assert_eq!(t, ["translate(0 0)", "translate(10 0)", "translate(20 0)", "translate(30 0)"]);
    }

    #[test]
    fn colours_points_and_paths_blend() {
        let (c, _) = track(r##"<rect width="5" height="5" style="fill:none;stroke:#000"><animate attributeName="stroke" values="#ff0000;blue" dur="2s" repeatCount="indefinite"/></rect>"##, "style", 1.0);
        assert_eq!(c, ["fill:none;stroke:#000;stroke:#ff0000", "fill:none;stroke:#000;stroke:#800080"]);
        let (p, _) = track(r#"<polygon points="0,0 10,0 5,5"><animate attributeName="points" to="0,0 20,0 5,15" dur="2s" repeatCount="indefinite"/></polygon>"#, "points", 1.0);
        assert_eq!(p, ["0,0 10,0 5,5", "0,0 15,0 5,10"]);
        let (d, _) = track(r#"<path d="M0 0 C10-5 20 5 30 0"><animate attributeName="d" values="M0 0 C10-5 20 5 30 0;M0 0C10 5,20-5,30 10" dur="2s" repeatCount="indefinite"/></path>"#, "d", 1.0);
        assert_eq!(d, ["M0 0 C10 -5 20 5 30 0", "M0 0 C10 0 20 0 30 5"]);
    }

    #[test]
    fn splines_ease_in_and_out() {
        let (x, _) = track(
            r#"<rect width="5" height="5"><animate attributeName="x" values="0;100" calcMode="spline" keySplines="0.42 0 0.58 1" dur="1s" repeatCount="indefinite"/></rect>"#,
            "x",
            4.0,
        );
        let x = floats(&x);
        assert!(x[1] < 20.0 && (x[2] - 50.0).abs() < 0.1 && x[3] > 80.0, "{x:?}");
    }

    #[test]
    fn event_timing_and_css_animation_are_ignored_with_a_warning() {
        let baked = bake(
            &svg(r#"<style>@keyframes spin { to { transform: rotate(360deg) } } rect { animation: spin 1s infinite }</style>
                   <rect width="5" height="5"><animate attributeName="x" from="0" to="9" begin="click" dur="1s"/>
                   <animate attributeName="y" from="0" to="9" begin="other.end" dur="1s"/>
                   <animate attributeName="width" from="0" to="9" dur="indefinite"/></rect>"#),
            12.0,
            600,
        );
        assert!(baked.documents.is_empty(), "nothing left to bake");
        let all = baked.warnings.join(" ");
        assert!(all.contains("CSS-Animationen") && all.contains("Ereignis") && all.contains("ohne feste Dauer"), "{all}");
    }

    #[test]
    fn limits_keep_hostile_documents_cheap() {
        // A very slow animation: capped at 20 s, and at the frame limit.
        let (_, baked) = track(r#"<circle r="1"><animate attributeName="r" from="1" to="2" dur="100h" repeatCount="indefinite"/></circle>"#, "r", 60.0);
        assert_eq!(baked.documents.len(), 600);
        assert!((baked.fps - 30.0).abs() < 1e-3, "20 s in 600 frames");
        // Awkward periods have no short common loop.
        let (_, baked) = track(
            r#"<circle r="1"><animate attributeName="r" from="1" to="2" dur="0.997s" repeatCount="indefinite"/><animate attributeName="cx" from="1" to="2" dur="1.009s" repeatCount="indefinite"/></circle>"#,
            "r",
            12.0,
        );
        assert_eq!(baked.documents.len(), 12);
        assert!(baked.warnings.iter().any(|w| w.contains("Sprung")));
        // Thousands of animations: only the first ones count, and it is quick.
        let many: String = (0..5000).map(|i| format!(r#"<rect width="1" height="1"><animate attributeName="x" from="0" to="{i}" dur="1s" repeatCount="indefinite"/></rect>"#)).collect();
        let started = std::time::Instant::now();
        let baked = bake(&svg(&many), 12.0, 600);
        assert!(started.elapsed().as_secs() < 20);
        assert!(baked.warnings.iter().any(|w| w.contains("500")));
        assert!(!baked.documents.is_empty());
    }

    #[test]
    fn entities_disable_baking() {
        let text = r#"<!DOCTYPE svg [<!ENTITY r "10">]><svg xmlns="http://www.w3.org/2000/svg"><circle r="&r;"><animate attributeName="r" from="1" to="2" dur="1s"/></circle></svg>"#;
        let baked = bake(text, 12.0, 600);
        assert!(baked.documents.is_empty());
        assert!(baked.warnings[0].contains("Entities"));
    }

    #[test]
    fn animated_values_cannot_break_out_of_their_attribute() {
        let (x, baked) = track(
            r#"<rect width="5" height="5" x='1'><set attributeName="x" to="&quot;&gt;&lt;script&gt;'" dur="1s" repeatCount="indefinite"/></rect>"#,
            "x",
            1.0,
        );
        assert_eq!(x, ["\"><script>'"]);
        assert!(!baked.documents[0].contains("<script>"));
    }

    #[test]
    fn event_handlers_links_and_ids_are_not_animatable() {
        let baked = bake(
            &svg(r#"<rect width="5" height="5"><set attributeName="onload" to="alert(1)" dur="1s"/><set attributeName="href" to="http://example.com/x.svg" dur="1s"/>
                   <set attributeName="xlink:href" to="http://example.com/x.svg" dur="1s"/><set attributeName="id" to="other" dur="1s"/><set attributeName="style" to="fill:red" dur="1s"/></rect>"#),
            12.0,
            600,
        );
        assert!(baked.documents.is_empty());
        assert_eq!(baked.warnings.len(), 5, "{:?}", baked.warnings);
    }

    #[test]
    fn clock_values_are_parsed() {
        assert_eq!(parse_clock("2s"), Some(2.0));
        assert_eq!(parse_clock("250ms"), Some(0.25));
        assert_eq!(parse_clock(" 1.5 "), Some(1.5));
        assert_eq!(parse_clock("2min"), Some(120.0));
        assert_eq!(parse_clock("01:30"), Some(90.0));
        assert_eq!(parse_clock("1:00:01.5"), Some(3601.5));
        assert_eq!(parse_clock("indefinite"), None);
        assert_eq!(parse_offset("-0.5s"), Some(-0.5));
        assert_eq!(parse_offset("click"), None);
        assert_eq!(parse_offset("foo.end+1s"), None);
    }
}
