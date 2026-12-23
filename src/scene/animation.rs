//! Values that follow a curve, as drawn in the timeline of the editor of Wallpaper Engine.

use super::value::{Value, Vector};
use serde_json::Value as Json;

/// One curve for each number of the value.
#[derive(Clone, Debug)]
pub struct Animation {
    pub name: String,
    pub frames_per_second: f32,
    /// In frames.
    pub length: f32,
    pub mode: Mode,
    /// Whether the curves are added to the value, instead of replacing it.
    pub relative: bool,
    channels: Vec<Vec<Key>>,
    /// Whether the last point leads back to the first one.
    closed: bool,
    pub playing: bool,
    pub rate: f32,
    /// The frame that is shown. For [`Mode::Mirror`], the second half is the way back.
    position: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Loop,
    Mirror,
    Single,
}

#[derive(Clone, Copy, Debug)]
struct Key {
    frame: f32,
    value: f32,
    /// The handles of the curve on both sides: a part of half the way to the next point, and a value.
    before: [f32; 2],
    after: [f32; 2],
    /// Keeps the value of the previous point until this one.
    step: bool,
}

impl Animation {
    pub fn read(json: &Json) -> Option<Self> {
        let channels: Vec<Vec<Key>> = (0..4)
            .map_while(|index| json[format!("c{index}")].as_array())
            .map(|keys| keys.iter().map(Key::read).collect())
            .collect();
        if channels.iter().all(Vec::is_empty) {
            return None;
        }
        let options = &json["options"];
        let number = |name: &str, usual: f64| options[name].as_f64().unwrap_or(usual) as f32;
        Some(Self {
            name: options["name"].as_str().unwrap_or_default().to_owned(),
            frames_per_second: number("fps", 30.0),
            length: number("length", 0.0).max(1.0),
            mode: match options["mode"].as_str() {
                Some("mirror") => Mode::Mirror,
                Some("single") => Mode::Single,
                _ => Mode::Loop,
            },
            relative: json["relative"].as_bool().unwrap_or_default(),
            channels,
            closed: options["wraploop"].as_bool().unwrap_or_default(),
            playing: !options["startpaused"].as_bool().unwrap_or_default(),
            rate: 1.0,
            position: 0.0,
        })
    }

    /// Goes on by a time in seconds. Says whether the value may have changed.
    pub fn advance(&mut self, seconds: f32) -> bool {
        if !self.playing {
            return false;
        }
        let position = self.position + seconds * self.frames_per_second * self.rate;
        let span = self.span();
        self.position = match self.mode {
            Mode::Loop | Mode::Mirror => position.rem_euclid(span),
            Mode::Single => {
                self.playing = (0.0..span).contains(&position);
                position.clamp(0.0, span)
            }
        };
        true
    }

    /// The frames until the animation repeats itself.
    fn span(&self) -> f32 {
        if self.mode == Mode::Mirror { self.length * 2.0 } else { self.length }
    }

    pub fn frame(&self) -> f32 {
        if self.position > self.length { self.length * 2.0 - self.position } else { self.position }
    }

    pub fn go_to(&mut self, frame: f32) {
        self.position = frame.clamp(0.0, self.length);
    }

    pub fn play(&mut self) {
        // An animation that came to its end starts again.
        if self.mode == Mode::Single && self.position >= self.length {
            self.position = 0.0;
        }
        self.playing = true;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.position = 0.0;
    }

    /// The animated form of `value`.
    pub fn apply(&self, value: &Value) -> Value {
        let frame = self.frame();
        let mut result = value.as_vector();
        result.count = result.count.max(self.channels.len());
        for (channel, part) in self.channels.iter().zip(&mut result.parts) {
            let Some(animated) = self.sample(channel, frame) else { continue };
            *part = if self.relative { *part + animated } else { animated };
        }
        match value {
            Value::Bool(_) => Value::Bool(result.parts[0] >= 0.5),
            _ if result.count == 1 => Value::Number(f64::from(result.parts[0])),
            _ => Value::Vector(Vector { parts: result.parts, count: result.count }),
        }
    }

    fn sample(&self, keys: &[Key], frame: f32) -> Option<f32> {
        let (first, last) = (keys.first()?, keys.last()?);
        if frame <= first.frame {
            return Some(first.value);
        }
        if frame >= last.frame {
            if !self.closed || last.frame >= self.length {
                return Some(last.value);
            }
            let before = first.after.map(|part| -part);
            return Some(between(last, &Key { frame: self.length, before, ..*first }, frame));
        }
        let next = keys.partition_point(|key| key.frame <= frame);
        Some(between(&keys[next - 1], &keys[next], frame))
    }
}

impl Key {
    fn read(json: &Json) -> Self {
        let number = |json: &Json| json.as_f64().unwrap_or_default() as f32;
        let handle = |json: &Json| match json["enabled"].as_bool() {
            Some(true) => [number(&json["x"]), number(&json["y"])],
            _ => [0.0; 2],
        };
        Self {
            frame: number(&json["frame"]),
            value: number(&json["value"]),
            before: handle(&json["back"]),
            after: handle(&json["front"]),
            step: json["step"].as_bool().unwrap_or_default(),
        }
    }
}

/// The value of the Bézier curve from one point to the next.
fn between(from: &Key, to: &Key, frame: f32) -> f32 {
    if to.step {
        return from.value;
    }
    let width = to.frame - from.frame;
    if width <= 0.0 {
        return to.value;
    }
    // All frames as parts of the way. The curve never goes back in time, or it would have two values at once.
    let (x1, x2) = ((from.after[0] / 2.0).clamp(0.0, 1.0), (1.0 + to.before[0] / 2.0).clamp(0.0, 1.0));
    let (y1, y2) = (from.value + from.after[1], to.value + to.before[1]);
    let curve = |a: f32, b: f32, c: f32, d: f32, at: f32| {
        let rest = 1.0 - at;
        rest * rest * rest * a + 3.0 * rest * rest * at * b + 3.0 * rest * at * at * c + at * at * at * d
    };
    let wanted = (frame - from.frame) / width;
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let middle = (low + high) / 2.0;
        if curve(0.0, x1, x2, 1.0, middle) < wanted { low = middle } else { high = middle }
    }
    curve(from.value, y1, y2, to.value, (low + high) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(frame: f32, value: f32) -> Json {
        json!({
            "frame": frame, "value": value,
            "back": { "enabled": true, "x": -1, "y": 0 }, "front": { "enabled": true, "x": 1, "y": 0 },
        })
    }

    fn animation(mode: &str, relative: bool) -> Animation {
        let options = json!({ "fps": 10, "length": 20, "mode": mode });
        let json = json!({ "c0": [key(0.0, 0.0), key(10.0, 1.0)], "options": options, "relative": relative });
        Animation::read(&json).unwrap()
    }

    #[test]
    fn eases_between_points() {
        let mut animation = animation("loop", false);
        let mut at = |frame| {
            animation.go_to(frame);
            animation.apply(&Value::Number(5.0)).as_f32()
        };
        assert_eq!((at(0.0), at(10.0), at(20.0)), (0.0, 1.0, 1.0));
        assert!((at(5.0) - 0.5).abs() < 1e-4);
        assert!(at(1.0) < 0.05 && at(9.0) > 0.95);
    }

    #[test]
    fn plays_in_all_ways() {
        let mut once = animation("single", false);
        assert!(once.advance(1.0) && once.frame() == 10.0);
        assert!(once.advance(5.0) && !once.playing && once.frame() == 20.0);
        assert!(!once.advance(1.0));
        once.play();
        assert_eq!(once.frame(), 0.0);
        let mut around = animation("loop", false);
        around.advance(2.5);
        assert!((around.frame() - 5.0).abs() < 1e-4);
        let mut back = animation("mirror", false);
        back.advance(2.5);
        assert!((back.frame() - 15.0).abs() < 1e-4);
    }

    #[test]
    fn adds_to_the_value() {
        let mut animation = animation("loop", true);
        animation.go_to(10.0);
        assert_eq!(animation.apply(&Value::Text("5 6 7".to_owned())), Value::vector([6.0, 6.0, 7.0]));
        assert_eq!(animation.apply(&Value::Number(5.0)), Value::Number(6.0));
    }

    #[test]
    fn closes_the_circle() {
        let options = json!({ "fps": 10, "length": 20, "mode": "loop", "wraploop": true });
        let json = json!({ "c0": [key(0.0, 0.0), key(10.0, 1.0)], "options": options });
        let mut animation = Animation::read(&json).unwrap();
        animation.go_to(15.0);
        assert!((animation.apply(&Value::None).as_f32() - 0.5).abs() < 1e-4);
    }
}
