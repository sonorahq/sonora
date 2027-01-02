//! What a plate stands on, drawn once on the processor as a picture of its own size. A picture
//! melts into its own blurred light where the name lies, and a name without a picture has a light
//! of its own behind reeded glass. Everything is measured in shares of the plate, so a plate looks
//! the same at every size, and it is worked out in floats and dithered at the very end, so its
//! dark gradients do not band.

use std::f64::consts::TAU;
use std::io::Cursor;

use fast_image_resize::FilterType;
use gpui::ImageCacheError;
use image::{DynamicImage, ImageDecoder as _, ImageReader, RgbaImage};
use unicode_normalization::UnicodeNormalization as _;
use unicode_normalization::char::is_combining_mark;

use crate::artwork::{affordable, picture_format, scaled};

/// How many times wider than tall a plate stands.
pub(crate) const ASPECT: f32 = 175. / 112.;

/// How many ribs stand side by side for each plate height of width.
const RIBS: f32 = 112. / 12.5;
/// How many times wider a rib sees than it is.
const SIGHT: f32 = 7.4;
/// How many samples across one device pixel the ribs are averaged from, so the edge between two of
/// them stays smooth wherever it falls.
const SAMPLES: u32 = 8;
/// The light and the dark side of a rib: how far across it, white or black, and how strongly. It ends
/// in a hairline, the seam to the next one.
const TONES: [(f32, f32, f32); 8] = [
    (0., 0., 0.08),
    (0.08, 1., 0.07),
    (0.5, 1., 0.),
    (0.5, 0., 0.),
    (0.92, 0., 0.13),
    (0.97, 0., 0.175),
    (0.97, 0., 0.34),
    (1., 0., 0.34),
];
/// The texels of the light behind the ribs.
const LIGHT: (u32, u32) = (44, 28);
/// The rows of the hazy copy a picture passes through on its way into its own light.
const HAZE: u32 = 28;
/// The side of the blurred copy of a picture and how far one pass of its blur reaches.
const SOFT: u32 = 40;
const REACH: i32 = 5;
const PASSES: usize = 3;
/// How much the colours of a blurred picture are lifted, the grey above which its light is held
/// back and how much of the light past that is left, so white words read over a white picture.
const VIVID: f32 = 1.5;
const BRIGHT: f32 = 100.;
const HELD: f32 = 0.34;
/// The white laid over a picture, since a black one would vanish on a black page.
const LIFT: f32 = 0.055;
/// The side a picture is scaled down to before its colour is read.
const SEEN: u32 = 24;
/// The chroma from which a picture lights a glass at full strength, the one below which its colour is
/// taken for grey, and how much chroma its pixels need on average.
const FULL: f64 = 0.1;
const LEAST: f64 = 0.018;
const SPREAD: f64 = 0.01;

/// The ground of the plate called `name`, `width` pixels wide and as tall as `ASPECT` makes it, in
/// BGRA. It stands on the encoded `picture` when there is one that decodes, and on the light of its
/// name otherwise.
pub(crate) fn draw(name: &str, picture: Option<&[u8]>, width: u32) -> RgbaImage {
    let width = width.max(1);
    let height = ((width as f32 / ASPECT).round() as u32).max(1);
    let picture = picture.and_then(|bytes| match decoded(bytes) {
        Ok(picture) => Some(picture),
        Err(error) => {
            log::debug!("ground: cannot decode the picture of {name}: {error}");
            None
        }
    });
    match picture {
        Some(picture) => melted(picture, width, height),
        None => lit(&Light::of(name), width, height),
    }
}

/// The reeded glass that stands in for the banner of a person, in BGRA. The name places its lights
/// and the encoded `picture` of the person colours them. Without a picture, or with a grey one, the
/// glass is grey and as `dark` as the theme. The website draws the same glass.
pub(crate) fn glass(
    name: &str,
    picture: Option<&[u8]>,
    dark: bool,
    width: u32,
    height: u32,
) -> RgbaImage {
    let picture = picture.and_then(|bytes| {
        decoded(bytes)
            .inspect_err(|error| log::debug!("ground: cannot decode a picture: {error}"))
            .ok()
    });
    let tint = picture
        .and_then(|picture| {
            let whole = [0, 0, picture.width(), picture.height()];
            tint(&scaled(&picture, whole, SEEN, SEEN, FilterType::Bilinear).into_rgba8())
        })
        .unwrap_or(match dark {
            true => Tint::Dark,
            false => Tint::Light,
        });
    let light = Light {
        tint,
        ..Light::of(name)
    };
    lit(&light, width.max(1), height.max(1))
}

/// The colour of a picture, or `None` when it is mostly grey. Vivid pixels count more.
fn tint(picture: &RgbaImage) -> Option<Tint> {
    let (mut a, mut b, mut weight) = (0., 0., 0.);
    for pixel in picture.pixels() {
        let (x, y) = oklab(over_black(pixel.0));
        let chroma = x.hypot(y);
        a += x * chroma;
        b += y * chroma;
        weight += chroma;
    }
    let count = f64::from(picture.width() * picture.height());
    let chroma = a.hypot(b) / weight;
    (weight >= SPREAD * count && chroma >= LEAST).then(|| Tint::Hue {
        degrees: b.atan2(a).to_degrees().rem_euclid(360.),
        strength: (chroma / FULL).min(1.),
    })
}

/// The `a` and `b` of an sRGB colour from 0 to 255 in OKLab.
fn oklab(color: [f32; 3]) -> (f64, f64) {
    let [red, green, blue] = color.map(|value| match f64::from(value) {
        value if value <= 10.31 => value / 3294.6,
        value => ((value / 255. + 0.055) / 1.055).powf(2.4),
    });
    let l = (0.4122214708 * red + 0.5363325363 * green + 0.0514459929 * blue).cbrt();
    let m = (0.2119034982 * red + 0.6806995451 * green + 0.1073969566 * blue).cbrt();
    let s = (0.0883024619 * red + 0.2817188376 * green + 0.6299787005 * blue).cbrt();
    (
        1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
    )
}

/// The first frame of an encoded picture, turned the way it was taken. One whose header claims more
/// than the `image` crate allows by default is refused before anything is allocated for it.
fn decoded(bytes: &[u8]) -> Result<DynamicImage, ImageCacheError> {
    let format = picture_format(bytes)
        .ok_or_else(|| ImageCacheError::Asset("the format is not one a plate shows".into()))?;
    let mut decoder = ImageReader::with_format(Cursor::new(bytes), format).into_decoder()?;
    affordable(&decoder)?;
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// The light of a name as the ribs show it, dark towards the bottom where the name lies. Light glass
/// keeps its brightness.
fn lit(light: &Light, width: u32, height: u32) -> RgbaImage {
    let ribbed = ribbed(&light.texels(), width, height);
    let mut row = vec![[0.; 3]; width as usize];
    let shade = match light.tint {
        Tint::Light => 0.,
        _ => 0.34,
    };
    painted(width, height, |y, share, line| {
        ribbed.row(y, height, &mut row);
        let dark = 1. - shade * segment(share, 0.45, 1.);
        for (into, color) in line.iter_mut().zip(&row) {
            *into = color.map(|channel| channel * dark);
        }
    })
}

/// A picture that fills the plate and melts into its own light towards the bottom.
fn melted(picture: DynamicImage, width: u32, height: u32) -> RgbaImage {
    let clear = filling(picture, width, height);
    let shrunk = |across: u32, down: u32| {
        let whole = [0, 0, width, height];
        let small = scaled(&clear, whole, across, down, FilterType::Bilinear);
        Texels::read(&small.into_rgba8())
    };
    let hazy = shrunk((HAZE as f32 * ASPECT).ceil() as u32, HAZE).widened(width);
    let soft = softened(shrunk(SOFT, SOFT)).widened(width);
    let clear = clear.into_rgba8();
    let mut haze = vec![[0.; 3]; width as usize];
    let mut glow = haze.clone();

    painted(width, height, |y, share, line| {
        hazy.row(y, height, &mut haze);
        soft.row(y, height, &mut glow);
        let (fogged, gone) = (segment(share, 0.36, 0.58), segment(share, 0.46, 0.74));
        let dark = 1. - 0.42 * segment(share, 0.38, 0.74);
        for (x, into) in line.iter_mut().enumerate() {
            let sharp = over_black(clear.get_pixel(x as u32, y).0);
            for channel in 0..3 {
                let mut value = sharp[channel];
                value += (haze[x][channel] - value) * fogged;
                value += (glow[x][channel] - value) * gone;
                value += (255. - value) * LIFT;
                into[channel] = value * dark;
            }
        }
    })
}

/// The middle of `picture`, scaled until it just covers `width` by `height`.
fn filling(picture: DynamicImage, width: u32, height: u32) -> DynamicImage {
    let (across, down) = (picture.width().max(1), picture.height().max(1));
    let part = (width as f32 / across as f32).max(height as f32 / down as f32);
    let cut = |whole: u32, wanted: u32| ((wanted as f32 / part).round() as u32).clamp(1, whole);
    let (cut_across, cut_down) = (cut(across, width), cut(down, height));
    let crop = [
        (across - cut_across) / 2,
        (down - cut_down) / 2,
        cut_across,
        cut_down,
    ];
    let filter = match part < 0.5 {
        true => FilterType::Hamming,
        false => FilterType::Bilinear,
    };
    scaled(&picture, crop, width, height, filter)
}

/// Blurs a small picture until only its light is left, lifts its colours and holds back what is
/// bright.
fn softened(picture: Texels) -> Texels {
    let mut plane = picture;
    for _ in 0..PASSES {
        plane = plane.passed(1, 0).passed(0, 1);
    }
    for color in &mut plane.colors {
        let [red, green, blue] = *color;
        let grey = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
        let held = match grey > BRIGHT {
            true => (BRIGHT + (grey - BRIGHT) * HELD) / grey,
            false => 1.,
        };
        *color = color.map(|channel| ((grey + (channel - grey) * VIVID) * held).clamp(0., 255.));
    }
    plane
}

/// What `light` looks like through the ribs, with the light and the dark side of each, as wide as
/// the plate and still as low as the light. Each rib is a lens that turns what it sees round.
fn ribbed(light: &Texels, width: u32, height: u32) -> Texels {
    let across = width as f32;
    let count = ribs(width, height);
    let rib = across / count;
    let mut colors = vec![[0.; 3]; (width * light.height) as usize];
    for x in 0..width {
        for sample in 0..SAMPLES {
            let at = x as f32 + (sample as f32 + 0.5) / SAMPLES as f32;
            let index = (at / rib).floor().min(count - 1.);
            let middle = (index + 0.5) * rib;
            // The outer ribs look past the plate, where the edge of the light goes on.
            let seen = middle - SIGHT * (at - middle);
            let share = (seen + rib * SIGHT / 2.) / (across + rib * SIGHT);
            let (tone, strength) = tone(at / rib - index);
            let taps = taps(share, light.width);
            for y in 0..light.height {
                let into = &mut colors[(y * width + x) as usize];
                let color = light.mixed(y, &taps);
                for channel in 0..3 {
                    let value = color[channel] + (tone * 255. - color[channel]) * strength;
                    into[channel] += value / SAMPLES as f32;
                }
            }
        }
    }
    Texels {
        width,
        height: light.height,
        colors,
    }
}

/// How many ribs a plate shows.
fn ribs(width: u32, height: u32) -> f32 {
    (width as f32 / height as f32 * RIBS).round().max(1.)
}

/// How white and how strong the shade `share` of the way across a rib is.
fn tone(share: f32) -> (f32, f32) {
    let next = TONES
        .iter()
        .position(|(at, ..)| *at > share)
        .unwrap_or(TONES.len() - 1)
        .max(1);
    let (from, to) = (TONES[next - 1], TONES[next]);
    let part = match to.0 > from.0 {
        true => ((share - from.0) / (to.0 - from.0)).clamp(0., 1.),
        false => 1.,
    };
    (
        from.1 + (to.1 - from.1) * part,
        from.2 + (to.2 - from.2) * part,
    )
}

/// A number that looks drawn by lot but is the same for `name` on every device (FNV-1a).
pub(crate) fn sum(name: &str) -> u32 {
    name.bytes().fold(2_166_136_261, |sum, byte| {
        (sum ^ u32::from(byte)).wrapping_mul(16_777_619)
    })
}

/// What colours the light behind the glass.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Tint {
    /// A hue and how strong it is, from 0 to 1.
    Hue { degrees: f64, strength: f64 },
    /// Grey glass for a dark page.
    Dark,
    /// Grey glass for a light page.
    Light,
}

impl Tint {
    /// The colour where the two lights shine as strongly as `near` and `far`, from 0 to 1.
    fn color(self, near: f64, far: f64) -> [f32; 3] {
        match self {
            Self::Hue { degrees, strength } => oklch(
                0.2 + 0.5 * near + 0.14 * far,
                (0.06 + 0.1 * near + 0.07 * far) * strength,
                degrees + 34. * far - 22. * near,
            ),
            Self::Dark => oklch(0.17 + 0.32 * near + 0.1 * far, 0., 0.),
            Self::Light => oklch(0.78 + 0.2 * near + 0.08 * far, 0., 0.),
        }
    }
}

/// The light behind the glass of a name that has no picture. It comes from the name alone, so a
/// genre looks the same everywhere, and its hue from the name's place in the alphabet, so a sorted
/// list runs through the colours in order. The phone app works it out the same way, to the digit.
struct Light {
    tint: Tint,
    near: (f64, f64),
    far: (f64, f64),
}

impl Light {
    fn of(name: &str) -> Self {
        let sum = sum(name);
        let chance = f64::from(sum % 9973) / 9973.;
        let mut letters = name
            .nfd()
            .filter(|letter| !is_combining_mark(*letter))
            .flat_map(char::to_lowercase)
            .map(|letter| i64::from(u32::from(letter)) - i64::from(u32::from('a')));
        let place = match letters.next() {
            Some(first @ 0..26) => {
                let next = letters.next().map_or(0, |next| next.clamp(0, 25));
                (first * 26 + next) as f64 / 676.
            }
            _ => chance,
        };
        let turn = chance * TAU;
        Self {
            tint: Tint::Hue {
                degrees: 20. + place * 320.,
                strength: 1.,
            },
            near: (0.5 + 0.42 * turn.cos(), 0.42 + 0.4 * turn.sin()),
            far: (
                0.5 - 0.45 * (turn + 0.6).cos(),
                0.5 - 0.4 * (turn + 0.6).sin(),
            ),
        }
    }

    /// Two soft lights on a dark ground, small enough to be worked out in no time and stretched
    /// smoothly.
    fn texels(&self) -> Texels {
        let (width, height) = LIGHT;
        let mut colors = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let u = (f64::from(x) + 0.5) / f64::from(width);
                let v = (f64::from(y) + 0.5) / f64::from(height);
                let glow = |(across, down): (f64, f64), wide: f64, tall: f64| {
                    (-((u - across).powi(2) * wide + (v - down).powi(2) * tall)).exp()
                };
                let near = glow(self.near, 3.4, 3.);
                let far = glow(self.far, 4., 4.);
                colors.push(self.tint.color(near, far));
            }
        }
        Texels {
            width,
            height,
            colors,
        }
    }
}

/// An sRGB colour from 0 to 255 out of OKLCH, where equal lightness looks equally light in every
/// hue.
fn oklch(light: f64, chroma: f64, degrees: f64) -> [f32; 3] {
    let angle = degrees.to_radians();
    let (a, b) = (chroma * angle.cos(), chroma * angle.sin());
    let l = (light + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (light - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (light - 0.0894841775 * a - 1.291485548 * b).powi(3);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
    ]
    .map(|value| {
        let curved = match value <= 0.0031308 {
            true => 12.92 * value,
            false => 1.055 * value.powf(1. / 2.4) - 0.055,
        };
        (curved * 255.).clamp(0., 255.) as f32
    })
}

/// A small picture in floats from 0 to 255, stretched with a cubic curve through its texels.
struct Texels {
    width: u32,
    height: u32,
    colors: Vec<[f32; 3]>,
}

/// The four texels a place between two is mixed from, and how much of each.
type Taps = [(u32, f32); 4];

impl Texels {
    fn read(picture: &RgbaImage) -> Self {
        Self {
            width: picture.width(),
            height: picture.height(),
            colors: picture.pixels().map(|pixel| over_black(pixel.0)).collect(),
        }
    }

    fn at(&self, x: u32, y: u32) -> [f32; 3] {
        self.colors[(y * self.width + x) as usize]
    }

    /// The colour of row `y` at the place `taps` stand for.
    fn mixed(&self, y: u32, taps: &Taps) -> [f32; 3] {
        let mut color = [0.; 3];
        for (x, weight) in taps {
            let texel = self.at(*x, y);
            for channel in 0..3 {
                color[channel] += texel[channel] * weight;
            }
        }
        color
    }

    /// The picture stretched sideways to `width`, its rows left as they are.
    fn widened(&self, width: u32) -> Self {
        let taps: Vec<Taps> = (0..width)
            .map(|x| taps((x as f32 + 0.5) / width as f32, self.width))
            .collect();
        let colors = (0..self.height)
            .flat_map(|y| taps.iter().map(move |taps| self.mixed(y, taps)))
            .collect();
        Self {
            width,
            height: self.height,
            colors,
        }
    }

    /// Fills `into` with the line `y` of the picture stretched to `height`.
    fn row(&self, y: u32, height: u32, into: &mut [[f32; 3]]) {
        let taps = taps((y as f32 + 0.5) / height as f32, self.height);
        for (x, color) in into.iter_mut().enumerate() {
            *color = [0.; 3];
            for (y, weight) in &taps {
                let texel = self.colors[*y as usize * self.width as usize + x];
                for channel in 0..3 {
                    color[channel] += texel[channel] * weight;
                }
            }
        }
    }

    /// One pass of a box blur along `(right, down)`, with the ends held.
    fn passed(&self, right: i32, down: i32) -> Self {
        let held = |at: i32, end: u32| at.clamp(0, end as i32 - 1) as u32;
        let mut colors = Vec::with_capacity(self.colors.len());
        for y in 0..self.height {
            for x in 0..self.width {
                let mut sum = [0.; 3];
                for shift in -REACH..=REACH {
                    let near = self.at(
                        held(x as i32 + shift * right, self.width),
                        held(y as i32 + shift * down, self.height),
                    );
                    for channel in 0..3 {
                        sum[channel] += near[channel];
                    }
                }
                colors.push(sum.map(|channel| channel / (REACH * 2 + 1) as f32));
            }
        }
        Self {
            width: self.width,
            height: self.height,
            colors,
        }
    }
}

/// The texels around the place `share` of the way along a line of `count`, weighted along a
/// Catmull-Rom curve with the ends held.
fn taps(share: f32, count: u32) -> Taps {
    let at = share * count as f32 - 0.5;
    let first = at.floor();
    let t = at - first;
    let (square, cube) = (t * t, t * t * t);
    let weights = [
        (-cube + 2. * square - t) / 2.,
        (3. * cube - 5. * square + 2.) / 2.,
        (-3. * cube + 4. * square + t) / 2.,
        (cube - square) / 2.,
    ];
    let mut shift = -1.;
    weights.map(|weight| {
        let texel = (first + shift).clamp(0., count as f32 - 1.) as u32;
        shift += 1.;
        (texel, weight)
    })
}

/// Draws a picture line by line in BGRA. `line` fills the colours of a line, from 0 to 255, given
/// its number and how far down the picture it lies.
fn painted(width: u32, height: u32, mut line: impl FnMut(u32, f32, &mut [[f32; 3]])) -> RgbaImage {
    let mut bytes = Vec::with_capacity((width * height * 4) as usize);
    let mut colors = vec![[0.; 3]; width as usize];
    for y in 0..height {
        line(y, (y as f32 + 0.5) / height as f32, &mut colors);
        for (x, [red, green, blue]) in colors.iter().enumerate() {
            let grain = grain(x as f32, y as f32);
            let step = |value: f32| (value + grain).clamp(0., 255.) as u8;
            bytes.extend_from_slice(&[step(*blue), step(*green), step(*red), 255]);
        }
    }
    RgbaImage::from_raw(width, height, bytes).unwrap_or_default()
}

/// The dither of a pixel, spread evenly from 0 to 1 with no pattern the eye can hold on to. Added
/// before the value is cut to 8 bits, it rounds each pixel up as often as its fraction asks for.
fn grain(x: f32, y: f32) -> f32 {
    (52.982_918 * (0.067_110_56 * x + 0.005_837_15 * y).fract()).fract()
}

/// How far `place` is through the stretch from `from` to `to`, from 0 to 1 and eased at both ends.
fn segment(place: f32, from: f32, to: f32) -> f32 {
    crate::motion::smoothstep((place - from) / (to - from))
}

fn over_black([red, green, blue, alpha]: [u8; 4]) -> [f32; 3] {
    [red, green, blue].map(|channel| f32::from(channel) * f32::from(alpha) / 255.)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hue of a name and its light in the first, the middle and the last texel, worked out
    /// from the phone app's own code, so a genre keeps its colours from one device to the other.
    #[test]
    fn a_name_has_the_light_it_has_on_the_phone() {
        let known: [(&str, f64, [[u8; 3]; 3]); 7] = [
            (
                "Electronic",
                74.4379,
                [[66, 49, 0], [160, 98, 0], [121, 66, 0]],
            ),
            (
                "Hip-Hop",
                109.9408,
                [[122, 100, 0], [104, 115, 0], [19, 60, 0]],
            ),
            (
                "americana",
                25.6805,
                [[76, 23, 24], [207, 82, 74], [79, 21, 13]],
            ),
            (
                "Élektro",
                74.4379,
                [[171, 93, 1], [146, 92, 0], [64, 48, 0]],
            ),
            ("90s", 212.0385, [[0, 162, 161], [0, 118, 160], [0, 49, 85]]),
            ("Рок", 33.2839, [[91, 28, 0], [187, 75, 45], [140, 58, 58]]),
            ("K-Pop", 143.0769, [[53, 94, 23], [0, 123, 53], [0, 36, 5]]),
        ];
        for (name, hue, texels) in known {
            let light = Light::of(name);
            let Tint::Hue { degrees, strength } = light.tint else {
                panic!("{name} has no hue");
            };
            assert!((degrees - hue).abs() < 1e-3, "{name}: {degrees}");
            assert_eq!(strength, 1., "{name}");
            let drawn = light.texels();
            let found = [(0, 0), (22, 14), (43, 27)]
                .map(|(x, y)| drawn.at(x, y).map(|channel| channel as u8));
            assert_eq!(found, texels, "{name}");
        }
    }

    /// A plate is stretched to its new size while the ground for that size is drawn, so its ribs
    /// must not be fewer or more in the new one.
    #[test]
    fn a_plate_has_as_many_ribs_at_every_size() {
        for width in 130..900 {
            let height = (width as f32 / ASPECT).round() as u32;
            assert_eq!(ribs(width, height), 14., "{width}");
        }
    }

    /// The website takes the same tint from the same pixels.
    #[test]
    fn a_glass_has_the_colour_of_the_picture() {
        let known = [
            ([[200, 40, 40], [200, 40, 40]], Some((26.7705, 1.))),
            ([[150, 110, 80], [90, 84, 80]], Some((57.7576, 0.5932))),
            ([[30, 60, 160], [240, 240, 240]], Some((266.0309, 1.))),
            ([[12, 12, 12], [230, 230, 230]], None),
        ];
        for (colors, expected) in known {
            let picture = RgbaImage::from_fn(2, 2, |x, _| {
                let [red, green, blue] = colors[x as usize];
                image::Rgba([red, green, blue, 255])
            });
            let found = tint(&picture).map(|tint| match tint {
                Tint::Hue { degrees, strength } => (degrees, strength),
                grey => panic!("{grey:?} is not taken from a picture"),
            });
            match (found, expected) {
                (Some(found), Some(expected)) => {
                    assert!((found.0 - expected.0).abs() < 0.01, "{colors:?}: {found:?}");
                    assert!(
                        (found.1 - expected.1).abs() < 0.001,
                        "{colors:?}: {found:?}"
                    );
                }
                (found, expected) => assert_eq!(found, expected, "{colors:?}"),
            }
        }
    }

    #[test]
    fn a_glass_without_a_colour_follows_the_theme() {
        let glass = |picture, dark| glass("ada", picture, dark, 64, 20);
        assert_eq!(glass(Some(b"nothing"), true), glass(None, true));
        let dark = glass(None, true);
        assert!(dark.pixels().all(|pixel| pixel.0[0] < 128));
        assert!(glass(None, false).pixels().all(|pixel| pixel.0[0] > 100));
    }

    #[test]
    fn a_picture_that_does_not_decode_leaves_the_light() {
        assert_eq!(draw("Rock", Some(b"nothing"), 64), draw("Rock", None, 64));
        assert_eq!(draw("Rock", None, 175).dimensions(), (175, 112));
    }
}
