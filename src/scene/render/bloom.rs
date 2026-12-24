//! What happens to the finished picture: the glow around everything that is bright, and the fade between two flights of
//! the camera.
//!
//! The simple glow takes the bright parts of the picture, makes them eight times smaller and blurs them in both
//! directions. The full one is for scenes in which colors can be brighter than white. It makes the bright parts smaller
//! again and again, and adds each size to the next larger one on the way back, so that the glow reaches far.

use super::chain::Scope;
use super::engine::Drawn;
use super::pass::{Bound, Manner, Pass};
use super::pipeline::Library;
use super::pool::Lent;
use crate::Result;
use crate::gpu::Surface;
use crate::scene::files::Files;
use crate::scene::material::{Blending, Material};
use crate::scene::object::General;
use crate::scene::value::{Value, Vector};
use std::rc::Rc;
use windows::Win32::Graphics::Dxgi::Common::*;

/// The format for colors that can be brighter than white, where nobody needs to see through them.
pub const BRIGHT: DXGI_FORMAT = DXGI_FORMAT_R11G11B10_FLOAT;

/// How often the full glow gets smaller at most.
const LEVELS: usize = 8;

/// What a scene wants its glow to be like.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Look {
    strength: f32,
    /// The brightness from which on things glow. The simple glow only uses the first number.
    threshold: [f32; 4],
    tint: [f32; 3],
    /// How much of each size gets into the next larger one.
    scatter: f32,
    levels: usize,
}

impl Look {
    fn simple(general: &General) -> Self {
        Self {
            strength: general.bloom_strength,
            threshold: [general.bloom_threshold, 0.0, 0.0, 0.0],
            tint: general.bloom_tint,
            ..Self::default()
        }
    }

    fn full(general: &General, [width, height]: [u32; 2]) -> Self {
        let most = width.min(height).max(1).ilog2().clamp(1, LEVELS as u32);
        let levels = general.bloom_hdr_iterations.clamp(1, most as i32);
        let (scatter, threshold) = (general.bloom_hdr_scatter, general.bloom_hdr_threshold);
        let feather = threshold * general.bloom_hdr_feather;
        Self {
            strength: general.bloom_hdr_strength / (scatter.powi(levels.max(2) - 2) + 1.0),
            threshold: [threshold, threshold - feather, 2.0 * feather, 0.25 / (feather + 0.00001)],
            tint: general.bloom_tint,
            scatter,
            levels: levels as usize,
        }
    }
}

/// The passes that make the glow, and the ones that put it over the picture.
pub struct Bloom {
    look: Look,
    kind: Kind,
}

enum Kind {
    /// Takes the bright parts, blurs them in both directions, and adds them to the picture.
    Simple([Pass; 4]),
    /// Takes the bright parts, makes them smaller, and larger again in two ways. The last one shows everything.
    Full([Pass; 5]),
}

/// Loads one of the materials that come with Wallpaper Engine for such things.
fn load(files: &Files, library: &Library, name: &str) -> Result<Pass> {
    let material = Material::load(files, &format!("materials/util/{name}.json"))?;
    let program = library.program(files, &material.shader)?;
    let combos = program.choose(&material.combos, |_| false);
    let mut pass = Pass::new(library.pipeline(files, &program, combos)?);
    pass.manner = Manner::of(&material);
    Ok(pass)
}

/// The passes that draw everything that is needed for a picture without a glow.
pub struct Finish {
    /// Brings a picture with bright colors to the screen.
    show: Pass,
    fade: Pass,
    /// How much of the picture was hidden the last time.
    hidden: f32,
}

impl Finish {
    pub fn load(files: &Files, library: &Library) -> Result<Self> {
        let (show, fade) = (load(files, library, "combine")?, load(files, library, "fade")?);
        Ok(Self { show, fade, hidden: 0.0 })
    }

    /// Hides a part of the picture behind a color. Says whether that differs from the last time.
    pub fn prepare(&mut self, scope: &Scope, hidden: f32, color: Option<&Value>) -> bool {
        let changed = std::mem::replace(&mut self.hidden, hidden) != hidden;
        if hidden <= 0.0 {
            return changed;
        }
        if let Some(color) = color.filter(|color| !color.is_none()) {
            self.fade.set("tint", color);
        }
        let drawn = Drawn { color: [1.0, 1.0, 1.0, hidden], ..Drawn::default() };
        changed | self.fade.prepare(scope.frame, &drawn)
    }

    pub fn show(&mut self, scope: &Scope, picture: &Surface, target: &Surface) -> Result<()> {
        self.show.prepare(scope.frame, &Drawn::default());
        scope.painter.draw_to(target, None);
        self.show.draw(scope.painter, &[Some(Bound::surface(picture)), None], &scope.painter.everything)
    }

    pub fn fade(&mut self, scope: &Scope, target: &Surface) -> Result<()> {
        if self.hidden <= 0.0 {
            return Ok(());
        }
        scope.painter.draw_to(target, None);
        self.fade.draw(scope.painter, &[], &scope.painter.everything)
    }
}

impl Bloom {
    pub fn load(files: &Files, library: &Library, full: bool) -> Result<Self> {
        let load = |name| load(files, library, name);
        let kind = if full {
            Kind::Full([
                load("hdr_downsample_bloom")?,
                load("hdr_downsample")?,
                load("hdr_upsample")?,
                load("hdr_upsample_cubic")?,
                load("combine_hdr_upsample_linear")?,
            ])
        } else {
            let mut last = load("combine")?;
            // The picture is already there, so that only the glow has to be added.
            last.manner.blending = Blending::Additive;
            let [start, across, down] = ["downsample_quarter_bloom", "downsample_eighth_blur_v", "blur_h_bloom"];
            Kind::Simple([load(start)?, load(across)?, load(down)?, last])
        };
        Ok(Self { look: Look::default(), kind })
    }

    /// Follows what the scene wants. Says whether that differs from the last time.
    pub fn prepare(&mut self, general: &General, size: [u32; 2]) -> bool {
        let look = match self.kind {
            Kind::Simple(_) => Look::simple(general),
            Kind::Full(_) => Look::full(general, size),
        };
        if look == self.look {
            return false;
        }
        self.look = look;
        let number = |number: f32| Value::Number(f64::from(number));
        let (Kind::Simple([first, ..]) | Kind::Full([first, ..])) = &mut self.kind;
        first.set("bloomstrength", &number(look.strength));
        first.set("bloomthreshold", &number(look.threshold[0]));
        first.set("blend", &Value::Vector(Vector::new(look.threshold)));
        first.set("bloomtint", &Value::Vector(Vector::new(look.tint)));
        if let Kind::Full([_, _, up, smooth, _]) = &mut self.kind {
            up.set("scatter", &number(look.scatter));
            smooth.set("scatter", &number(look.scatter));
        }
        true
    }

    /// Adds the glow to a picture and brings it to `target`. For the simple glow, both have to be the same.
    pub fn draw(&mut self, scope: &Scope, picture: &Surface, target: &Surface) -> Result<()> {
        let (width, height) = (picture.width, picture.height);
        let part = |divisor: u32| [(width / divisor).max(1), (height / divisor).max(1)];
        match &mut self.kind {
            Kind::Simple([first, across, down, last]) => {
                let bright = scope.pool.take(part(4), picture.format, false)?;
                run(scope, first, picture, &bright, 1.0)?;
                let blurred = scope.pool.take(part(8), picture.format, false)?;
                run(scope, across, &bright, &blurred, 1.0)?;
                let glow = scope.pool.take(part(8), picture.format, false)?;
                run(scope, down, &blurred, &glow, 1.0)?;
                last.prepare(scope.frame, &Drawn::default());
                scope.painter.draw_to(target, None);
                last.draw(scope.painter, &[None, Some(Bound::surface(&glow))], &scope.painter.everything)
            }
            Kind::Full([first, smaller, larger, smooth, last]) => {
                let count = self.look.levels;
                let mut levels: Vec<Rc<Lent>> = Vec::with_capacity(count);
                for index in 0..count {
                    let level = scope.pool.take(part(2 << index), BRIGHT, false)?;
                    let (pass, source) = match levels.last() {
                        Some(before) => (&mut *smaller, &***before),
                        None => (&mut *first, picture),
                    };
                    run(scope, pass, source, &level, (1 << index) as f32)?;
                    levels.push(level);
                }
                for index in (1..count).rev() {
                    // The smallest pictures would show their pixels.
                    let pass = if index + 2 < count { &mut *larger } else { &mut *smooth };
                    run(scope, pass, &levels[index], &levels[index - 1], (1 << index) as f32)?;
                }
                last.prepare(scope.frame, &Drawn::default());
                scope.painter.draw_to(target, None);
                let inputs = [Some(Bound::surface(picture)), Some(Bound::surface(&levels[0]))];
                last.draw(scope.painter, &inputs, &scope.painter.everything)
            }
        }
    }
}

/// Draws one picture to another one. `distance` says how many pixels of the screen are between two samples.
fn run(scope: &Scope, pass: &mut Pass, source: &Surface, target: &Surface, distance: f32) -> Result<()> {
    let [x, y] = scope.frame.screen.map(|side| distance / side);
    let mut render_vars = [[0.0; 4]; 5];
    render_vars[0] = [x, y, -x, -y];
    pass.prepare(scope.frame, &Drawn { render_vars, ..Drawn::default() });
    scope.painter.draw_to(target, None);
    pass.draw(scope.painter, &[Some(Bound::surface(source))], &scope.painter.everything)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glows_as_the_scene_wants() {
        let general = General { bloom_hdr_threshold: 0.8, bloom_hdr_feather: 0.5, ..General::default() };
        let look = Look::full(&general, [3840, 2160]);
        assert_eq!(look.levels, 8);
        assert!((look.strength - 2.0 / (1.619_f32.powi(6) + 1.0)).abs() < 1e-5);
        let close = look.threshold.iter().zip([0.8, 0.4, 0.8, 0.625]).all(|(a, b)| (a - b).abs() < 1e-3);
        assert!(close, "{:?}", look.threshold);
        assert_eq!(Look::full(&general, [64, 20]).levels, 4);
        let single = General { bloom_hdr_iterations: 0, ..General::default() };
        assert_eq!((Look::full(&single, [640, 480]).levels, Look::full(&single, [640, 480]).strength), (1, 1.0));
    }
}
