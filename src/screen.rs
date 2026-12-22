use crate::action::{Coordinates, Point};
use anyhow::{Context, Result, ensure};
use image::{DynamicImage, RgbImage, RgbaImage, codecs::jpeg::JpegEncoder, imageops::FilterType};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Detail {
    #[value(help = "Safe for every supported model and cheaper")]
    Standard,
    #[value(skip)]
    Frame,
    #[value(help = "Sharper, for models that accept large images")]
    High,
}

impl Detail {
    /// Returns the size that services accept.
    /// @return `(u32, u32)` - longest edge and most tiles
    fn limits(self) -> (u32, u32) {
        match self {
            Detail::Standard => (1568, 1568),
            Detail::Frame => (784, 784),
            Detail::High => (1988, 4784),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Area {
    /// Tells whether a point is inside.
    /// @param p `Point` - the point
    /// @return `bool` - true if it is
    pub fn contains(&self, p: Point) -> bool {
        (self.x..self.x + self.width).contains(&p.x)
            && (self.y..self.y + self.height).contains(&p.y)
    }

    /// Returns the surface.
    /// @return `f64` - width times height
    pub fn size(&self) -> f64 {
        self.width * self.height
    }
}

#[derive(Debug, Clone)]
pub struct Shot {
    image: RgbImage,
    area: Area,
}

impl Shot {
    /// Shrinks a capture to the size for the model.
    /// @param raw `RgbaImage` - the pixels
    /// @param area `Area` - what it shows, in OS coordinates
    /// @param detail `Detail` - size to keep to
    /// @return `Result<Self>` - the screenshot
    pub fn new(raw: RgbaImage, area: Area, detail: Detail) -> Result<Self> {
        ensure!(raw.width() > 0 && raw.height() > 0, "empty screenshot");
        let (w, h) = fit(raw.width(), raw.height(), detail);
        let full = DynamicImage::ImageRgba8(raw);
        let image = if (full.width(), full.height()) == (w, h) {
            full
        } else {
            full.resize_exact(w, h, FilterType::Triangle)
        };
        Ok(Self {
            image: image.into_rgb8(),
            area,
        })
    }

    /// Returns the size of the image.
    /// @return `(u32, u32)` - width and height in pixels
    pub fn size(&self) -> (u32, u32) {
        self.image.dimensions()
    }

    /// Covers areas with black.
    /// @param areas `&[Area]` - OS coordinates
    /// @return `Shot` - a copy without them
    pub fn hidden(&self, areas: &[Area]) -> Shot {
        let mut shot = self.clone();
        let (w, h) = self.size();
        for area in areas {
            let from = self.from_desktop(Point {
                x: area.x,
                y: area.y,
            });
            let to = self.from_desktop(Point {
                x: area.x + area.width,
                y: area.y + area.height,
            });
            let span = |a: f64, b: f64, most: u32| {
                a.floor().clamp(0.0, f64::from(most)) as u32
                    ..b.ceil().clamp(0.0, f64::from(most)) as u32
            };
            for y in span(from.y, to.y, h) {
                for x in span(from.x, to.x, w) {
                    shot.image.put_pixel(x, y, image::Rgb([0, 0, 0]));
                }
            }
        }
        shot
    }

    /// Encodes the image.
    /// @return `Result<Vec<u8>>` - the JPEG file
    pub fn jpeg(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(&mut out, 85)
            .encode_image(&self.image)
            .context("could not encode the screenshot")?;
        Ok(out)
    }

    /// Converts model coordinates to image pixels and rejects points outside.
    /// @param p `Point` - the model's position
    /// @param coordinates `Coordinates` - how the model gives positions
    /// @return `Result<Point>` - image pixels
    pub fn to_image(&self, p: Point, coordinates: Coordinates) -> Result<Point> {
        let (w, h) = self.size();
        let (w, h) = (f64::from(w), f64::from(h));
        let q = match coordinates {
            Coordinates::Pixels => p,
            Coordinates::Norm1000 => Point {
                x: p.x / 1000.0 * w,
                y: p.y / 1000.0 * h,
            },
        };
        ensure!(
            (0.0..=w).contains(&q.x) && (0.0..=h).contains(&q.y),
            "({}, {}) is outside the screenshot",
            p.x,
            p.y
        );
        Ok(Point {
            x: q.x.min(w - 1.0),
            y: q.y.min(h - 1.0),
        })
    }

    /// Converts image pixels to OS coordinates.
    /// @param p `Point` - image pixels
    /// @return `Point` - OS coordinates
    pub fn to_desktop(&self, p: Point) -> Point {
        let (w, h) = self.size();
        Point {
            x: self.area.x + p.x * self.area.width / f64::from(w),
            y: self.area.y + p.y * self.area.height / f64::from(h),
        }
    }

    /// Reverses `to_desktop`.
    /// @param p `Point` - OS coordinates
    /// @return `Point` - image pixels
    pub fn from_desktop(&self, p: Point) -> Point {
        let (w, h) = self.size();
        Point {
            x: (p.x - self.area.x) * f64::from(w) / self.area.width,
            y: (p.y - self.area.y) * f64::from(h) / self.area.height,
        }
    }

    /// Reverses `to_image`.
    /// @param p `Point` - image pixels
    /// @param coordinates `Coordinates` - how the model gives positions
    /// @return `Point` - the model's position
    pub fn to_model(&self, p: Point, coordinates: Coordinates) -> Point {
        let (w, h) = self.size();
        match coordinates {
            Coordinates::Pixels => p,
            Coordinates::Norm1000 => Point {
                x: p.x / f64::from(w) * 1000.0,
                y: p.y / f64::from(h) * 1000.0,
            },
        }
    }

    /// Compares blocks, ignoring noise and a blinking cursor.
    /// @param other `&Shot` - screenshot to compare
    /// @return `bool` - true if nothing changed
    pub fn same(&self, other: &Shot) -> bool {
        const BLOCK: usize = 16;
        const MAX_MEAN_DIFFERENCE: u32 = 12;
        if self.size() != other.size() {
            return false;
        }
        let width = self.size().0 as usize;
        let mut sums = vec![(0u32, 0u32); width.div_ceil(BLOCK)];
        let rows = self.image.rows().zip(other.image.rows()).enumerate();
        let last = self.size().1 as usize - 1;
        for (y, (a, b)) in rows {
            for (x, (a, b)) in a.zip(b).enumerate() {
                let (sum, n) = &mut sums[x / BLOCK];
                *sum +=
                    a.0.iter()
                        .zip(b.0)
                        .map(|(a, b)| u32::from(a.abs_diff(b)))
                        .sum::<u32>();
                *n += 3;
            }
            if y % BLOCK == BLOCK - 1 || y == last {
                if sums.iter().any(|(sum, n)| sum / n > MAX_MEAN_DIFFERENCE) {
                    return false;
                }
                sums.fill((0, 0));
            }
        }
        true
    }

    /// Compares the pixels around `p`.
    /// @param other `&Shot` - screenshot to compare
    /// @param p `Point` - image pixels
    /// @return `bool` - true if nothing changed there
    pub fn same_around(&self, other: &Shot, p: Point) -> bool {
        const RADIUS: i64 = 20;
        const MAX_MEAN_DIFFERENCE: f64 = 20.0;
        if self.size() != other.size() || self.area != other.area {
            return false;
        }
        let (w, h) = self.size();
        let (cx, cy) = (p.x as i64, p.y as i64);
        let (mut sum, mut n) = (0u64, 0u64);
        for y in (cy - RADIUS).max(0)..(cy + RADIUS).min(h.into()) {
            for x in (cx - RADIUS).max(0)..(cx + RADIUS).min(w.into()) {
                let a = self.image.get_pixel(x as u32, y as u32).0;
                let b = other.image.get_pixel(x as u32, y as u32).0;
                for (a, b) in a.iter().zip(b) {
                    sum += u64::from(a.abs_diff(b));
                    n += 1;
                }
            }
        }
        n > 0 && (sum as f64 / n as f64) <= MAX_MEAN_DIFFERENCE
    }
}

/// Finds the largest size of the same shape that services will not resize.
/// @param width `u32` - width in pixels
/// @param height `u32` - height in pixels
/// @param detail `Detail` - size to keep to
/// @return `(u32, u32)` - width and height
fn fit(width: u32, height: u32, detail: Detail) -> (u32, u32) {
    let (edge, tiles) = detail.limits();
    let fits = |w: u32, h: u32| {
        let (tw, th) = (w.div_ceil(28), h.div_ceil(28));
        tw * 28 <= edge && th * 28 <= edge && tw * th <= tiles
    };
    if fits(width, height) {
        return (width, height);
    }
    let long = width.max(height);
    let size = |l: u32| {
        let scale = |v: u32| ((u64::from(v) * u64::from(l)) / u64::from(long)).max(1) as u32;
        (scale(width), scale(height))
    };
    let (mut lo, mut hi) = (1, long);
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        let (w, h) = size(mid);
        if fits(w, h) { lo = mid } else { hi = mid }
    }
    size(lo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// Builds a plain screenshot.
    /// @param w `u32` - width in pixels
    /// @param h `u32` - height in pixels
    /// @param color `u8` - its brightness
    /// @param area `Area` - what it shows
    /// @return `Shot` - the screenshot
    fn shot(w: u32, h: u32, color: u8, area: Area) -> Shot {
        let raw = RgbaImage::from_pixel(w, h, Rgba([color, color, color, 255]));
        Shot::new(raw, area, Detail::Standard).unwrap()
    }

    const AREA: Area = Area {
        x: -1512.0,
        y: 100.0,
        width: 1512.0,
        height: 982.0,
    };

    #[test]
    fn hidden_areas_are_black_and_the_rest_is_kept() {
        let s = shot(756, 491, 200, AREA);
        let field = Area {
            x: AREA.x + 100.0,
            y: AREA.y + 50.0,
            width: 200.0,
            height: 30.0,
        };
        let hidden = s.hidden(&[field]);
        assert_eq!(hidden.image.get_pixel(75, 30).0, [0, 0, 0]);
        assert_eq!(hidden.image.get_pixel(149, 39).0, [0, 0, 0]);
        assert_eq!(hidden.image.get_pixel(151, 30).0, [200, 200, 200]);
        assert_eq!(s.image.get_pixel(75, 30).0, [200, 200, 200]);
    }

    #[test]
    fn fit_respects_limits_and_shape() {
        for (w, h) in [
            (1920, 1080),
            (3024, 1964),
            (1080, 1920),
            (7680, 2160),
            (800, 600),
        ] {
            for detail in [Detail::Standard, Detail::High] {
                let (edge, tiles) = detail.limits();
                let (a, b) = fit(w, h, detail);
                assert!(a <= edge && b <= edge && a.div_ceil(28) * b.div_ceil(28) <= tiles);
                let drift = (f64::from(a) / f64::from(b)) / (f64::from(w) / f64::from(h));
                assert!((drift - 1.0).abs() < 0.01, "{w}x{h} -> {a}x{b}");
            }
        }
        assert_eq!(fit(800, 600, Detail::Standard), (800, 600));
    }

    #[test]
    fn maps_center_on_a_scaled_secondary_monitor() {
        let s = shot(3024, 1964, 0, AREA);
        let p = s
            .to_image(Point { x: 500.0, y: 500.0 }, Coordinates::Norm1000)
            .unwrap();
        let d = s.to_desktop(p);
        assert!(
            (d.x + 756.0).abs() < 1.0 && (d.y - 591.0).abs() < 1.0,
            "{d:?}"
        );
    }

    #[test]
    fn refuses_points_outside() {
        let s = shot(800, 600, 0, AREA);
        assert!(
            s.to_image(Point { x: 801.0, y: 1.0 }, Coordinates::Pixels)
                .is_err()
        );
        assert!(
            s.to_image(Point { x: -1.0, y: 1.0 }, Coordinates::Pixels)
                .is_err()
        );
        assert!(
            s.to_image(Point { x: 800.0, y: 600.0 }, Coordinates::Pixels)
                .is_ok()
        );
    }

    #[test]
    fn detects_changes_near_the_target() {
        let p = Point { x: 5.0, y: 5.0 };
        let a = shot(100, 100, 200, AREA);
        assert!(a.same_around(&shot(100, 100, 205, AREA), p));
        assert!(!a.same_around(&shot(100, 100, 20, AREA), p));
        assert!(!a.same_around(&shot(120, 100, 200, AREA), p));
    }
}
