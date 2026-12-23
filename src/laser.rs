//! Shared laser data model.
//!
//! Coordinates are normalized: x and y run from -1.0 to 1.0, with (0, 0) in the
//! centre of the projection area and +y pointing up. Colours run from 0.0 to 1.0.
//! Output drivers (simulator, LaserCube, Ether Dream) convert from this model.

/// Points per second the scanner is driven at. 30k is what Wicked Lasers
/// suggests for the LaserCube and what most show lasers handle comfortably.
pub const POINTS_PER_SECOND: u32 = 30_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb { r: 0.0, g: 0.0, b: 0.0 };

    pub fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    /// Hue in turns (0..1), full saturation and value.
    pub fn from_hue(hue: f32) -> Self {
        let h = hue.rem_euclid(1.0) * 6.0;
        let x = 1.0 - ((h % 2.0) - 1.0).abs();
        let (r, g, b) = match h as u32 {
            0 => (1.0, x, 0.0),
            1 => (x, 1.0, 0.0),
            2 => (0.0, 1.0, x),
            3 => (0.0, x, 1.0),
            4 => (x, 0.0, 1.0),
            _ => (1.0, 0.0, x),
        };
        Self { r, g, b }
    }

    pub fn scaled(self, k: f32) -> Self {
        Self { r: self.r * k, g: self.g * k, b: self.b * k }
    }

    pub fn is_lit(self) -> bool {
        self.r > 0.0 || self.g > 0.0 || self.b > 0.0
    }
}

/// One sample sent to the scanner: a position and the beam colour at it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub color: Rgb,
}

impl Point {
    pub fn lit(x: f32, y: f32, color: Rgb) -> Self {
        Self { x, y, color }
    }

    pub fn blank(x: f32, y: f32) -> Self {
        Self { x, y, color: Rgb::BLACK }
    }

    pub fn is_lit(&self) -> bool {
        self.color.is_lit()
    }
}

/// Vector geometry an effect produces: a lit polyline. The scanner stage turns
/// a list of strokes into a point stream, adding blanked travel between them.
#[derive(Clone, Debug, Default)]
pub struct Stroke {
    pub points: Vec<(f32, f32)>,
    pub color: Rgb,
    /// Closed shapes repeat their first point at the end.
    pub closed: bool,
}

impl Stroke {
    pub fn open(points: Vec<(f32, f32)>, color: Rgb) -> Self {
        Self { points, color, closed: false }
    }

    pub fn closed(points: Vec<(f32, f32)>, color: Rgb) -> Self {
        Self { points, color, closed: true }
    }
}
