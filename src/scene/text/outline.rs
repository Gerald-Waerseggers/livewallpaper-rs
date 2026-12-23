//! Fills the outlines of letters, and works out how far each pixel is from the nearest edge.
//!
//! DirectWrite can fill letters itself, but only up to a certain size.

use std::cell::RefCell;
use std::rc::Rc;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::core::implement;
use windows_numerics::Vector2;

/// How far a line may be from the curve that it stands for, in pixels.
const TOLERANCE: f32 = 0.1;

/// Closed shapes made of straight lines.
#[derive(Clone, Default)]
pub struct Outline {
    lines: Vec<[[f32; 2]; 2]>,
}

/// How much of each pixel is covered, from 0 to 1.
pub struct Cover {
    pub left: i32,
    pub top: i32,
    pub width: usize,
    pub height: usize,
    pub values: Vec<f32>,
}

impl Outline {
    /// Collects the outline that `draw` gives to a sink of Direct2D.
    pub fn collect(
        draw: impl FnOnce(&ID2D1SimplifiedGeometrySink) -> windows::core::Result<()>,
    ) -> windows::core::Result<Self> {
        let pen = Rc::new(RefCell::new(Pen::default()));
        draw(&Sink(pen.clone()).into())?;
        Ok(pen.take().outline)
    }

    /// Fills the shapes, which are moved before that.
    pub fn fill(&self, x: f32, y: f32) -> Option<Cover> {
        let points = || self.lines.iter().flatten();
        let lowest = |axis: usize| points().map(|point| point[axis]).min_by(f32::total_cmp);
        let highest = |axis: usize| points().map(|point| point[axis]).max_by(f32::total_cmp);
        let (left, top) = ((lowest(0)? + x).floor(), (lowest(1)? + y).floor());
        let (right, bottom) = ((highest(0)? + x).ceil(), (highest(1)? + y).ceil());
        let (width, height) = ((right - left) as usize, (bottom - top) as usize);
        if width == 0 || height == 0 || width > 32768 || height > 32768 {
            return None;
        }
        // Each line adds to the row what it changes about all pixels to its right. The sums are the covered parts.
        let stride = width + 2;
        let mut changes = vec![0.0_f32; stride * height];
        for &[from, to] in &self.lines {
            let place = |[px, py]: [f32; 2]| [px + x - left, py + y - top];
            add(&mut changes, stride, height, place(from), place(to));
        }
        let mut values = Vec::with_capacity(width * height);
        for row in changes.chunks_exact(stride) {
            let mut sum = 0.0;
            values.extend(row[..width].iter().map(|change| {
                sum += change;
                sum.abs().min(1.0)
            }));
        }
        Some(Cover { left: left as i32, top: top as i32, width, height, values })
    }
}

/// Adds a line to the changes. It covers everything to its right, in each row as much as it is high there.
fn add(changes: &mut [f32], stride: usize, height: usize, from: [f32; 2], to: [f32; 2]) {
    if from[1] == to[1] {
        return;
    }
    let (sign, upper, lower) = if from[1] < to[1] { (1.0, from, to) } else { (-1.0, to, from) };
    let slope = (lower[0] - upper[0]) / (lower[1] - upper[1]);
    let first = upper[1].max(0.0) as usize;
    let last = (lower[1].ceil() as usize).min(height);
    for row in first..last {
        let start = upper[1].max(row as f32);
        let end = lower[1].min(row as f32 + 1.0);
        let part = (end - start) * sign;
        let at = |y: f32| upper[0] + (y - upper[1]) * slope;
        let (one, other) = (at(start), at(end));
        let (left, right) = (one.min(other).max(0.0), one.max(other).max(0.0));
        let row = &mut changes[row * stride..(row + 1) * stride];
        let column = (left as usize).min(stride - 2);
        let limit = (right.ceil() as usize).min(stride - 1);
        if limit <= column + 1 {
            // The line stays in one pixel, which is covered from the middle of the line on.
            let inside = (left + right) / 2.0 - column as f32;
            row[column] += part * (1.0 - inside);
            row[column + 1] += part * inside;
            continue;
        }
        // What is covered of a pixel is the area to the right of the line in it. The changes are the differences.
        let speed = 1.0 / (right - left);
        let mut before = 0.0;
        for (number, change) in row[column..limit].iter_mut().enumerate() {
            let pixel = (column + number) as f32;
            let (enter, leave) = (left.max(pixel), right.min(pixel + 1.0));
            // How much of the height the line has done when it enters and leaves the pixel.
            let (begin, finish) = ((enter - left) * speed, (leave - left) * speed);
            let covered = begin * 1.0 + (finish - begin) * (pixel + 1.0 - (enter + leave) / 2.0);
            *change += part * (covered - before);
            before = covered;
        }
        row[limit] += part * (1.0 - before);
    }
}

impl Cover {
    /// The distance of each pixel from the nearest edge, positive inside of the shapes. The picture grows by
    /// `margin` on each side, because the distances outside are needed as well.
    pub fn distances(&self, margin: usize) -> Cover {
        let (width, height) = (self.width + 2 * margin, self.height + 2 * margin);
        let mut outside = vec![FAR; width * height];
        let mut inside = vec![0.0; width * height];
        for (number, row) in self.values.chunks_exact(self.width).enumerate() {
            let start = (number + margin) * width + margin;
            for (index, &value) in row.iter().enumerate() {
                let place = start + index;
                // A pixel that is covered by half has the edge in its middle.
                let away = 0.5 - value;
                (outside[place], inside[place]) = match value {
                    value if value >= 1.0 => (0.0, FAR),
                    value if value <= 0.0 => (FAR, 0.0),
                    _ => (away.max(0.0).powi(2), away.min(0.0).powi(2)),
                };
            }
        }
        spread(&mut outside, width, height);
        spread(&mut inside, width, height);
        let values = outside.iter().zip(&inside).map(|(outside, inside)| inside.sqrt() - outside.sqrt());
        let margin = margin as i32;
        Cover { left: self.left - margin, top: self.top - margin, width, height, values: values.collect() }
    }
}

/// Farther than anything in a picture, squared.
const FAR: f32 = 1e12;

/// Turns squared distances that are only known for a few pixels into the smallest one for each pixel. This is the
/// method of Felzenszwalb and Huttenlocher, which goes over the columns and then over the rows.
fn spread(grid: &mut [f32], width: usize, height: usize) {
    let longest = width.max(height);
    let (mut line, mut result) = (vec![0.0; longest], vec![0.0; longest]);
    let mut work = (vec![0; longest], vec![0.0; longest + 1]);
    for x in 0..width {
        for y in 0..height {
            line[y] = grid[y * width + x];
        }
        spread_line(&line[..height], &mut result[..height], &mut work);
        for y in 0..height {
            grid[y * width + x] = result[y];
        }
    }
    for row in grid.chunks_exact_mut(width) {
        line[..width].copy_from_slice(row);
        spread_line(&line[..width], row, &mut work);
    }
}

fn spread_line(line: &[f32], result: &mut [f32], (roots, borders): &mut (Vec<usize>, Vec<f32>)) {
    let mut last = 0;
    roots[0] = 0;
    (borders[0], borders[1]) = (f32::NEG_INFINITY, f32::INFINITY);
    let square = |index: usize| (index * index) as f32;
    for index in 1..line.len() {
        // Where the curve that starts here gets below the one before it.
        let mut border;
        loop {
            let root = roots[last];
            let difference = (line[index] + square(index)) - (line[root] + square(root));
            border = difference / (2.0 * (index - root) as f32);
            if border > borders[last] || last == 0 {
                break;
            }
            last -= 1;
        }
        if border > borders[last] {
            last += 1;
        } else {
            border = f32::NEG_INFINITY;
        }
        roots[last] = index;
        (borders[last], borders[last + 1]) = (border, f32::INFINITY);
    }
    let mut at = 0;
    for (index, result) in result.iter_mut().enumerate() {
        while borders[at + 1] < index as f32 {
            at += 1;
        }
        let root = roots[at];
        *result = (index as f32 - root as f32).powi(2) + line[root];
    }
}

/// Turns curves into lines.
#[derive(Default)]
struct Pen {
    outline: Outline,
    start: [f32; 2],
    at: [f32; 2],
}

impl Pen {
    fn line_to(&mut self, to: [f32; 2]) {
        self.outline.lines.push([self.at, to]);
        self.at = to;
    }

    fn curve_to(&mut self, one: [f32; 2], two: [f32; 2], to: [f32; 2]) {
        let from = self.at;
        let bend = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (a[0] - 2.0 * b[0] + c[0]).hypot(a[1] - 2.0 * b[1] + c[1]);
        let bent = bend(from, one, two).max(bend(one, two, to));
        let steps = (bent * 0.75 / TOLERANCE).sqrt().ceil().clamp(1.0, 200.0);
        for step in 1..steps as usize {
            let t = step as f32 / steps;
            let s = 1.0 - t;
            let at = |axis: usize| {
                s * s * s * from[axis]
                    + 3.0 * s * s * t * one[axis]
                    + 3.0 * s * t * t * two[axis]
                    + t * t * t * to[axis]
            };
            self.line_to([at(0), at(1)]);
        }
        self.line_to(to);
    }
}

#[implement(ID2D1SimplifiedGeometrySink)]
struct Sink(Rc<RefCell<Pen>>);

fn point(vector: &Vector2) -> [f32; 2] {
    [vector.X, vector.Y]
}

#[allow(non_snake_case)]
impl ID2D1SimplifiedGeometrySink_Impl for Sink_Impl {
    fn SetFillMode(&self, _: D2D1_FILL_MODE) {}

    fn SetSegmentFlags(&self, _: D2D1_PATH_SEGMENT) {}

    fn BeginFigure(&self, start: &Vector2, _: D2D1_FIGURE_BEGIN) {
        let mut pen = self.0.borrow_mut();
        (pen.start, pen.at) = (point(start), point(start));
    }

    fn AddLines(&self, points: *const Vector2, count: u32) {
        // SAFETY: the caller has this many points.
        let points = unsafe { std::slice::from_raw_parts(points, count as usize) };
        points.iter().for_each(|to| self.0.borrow_mut().line_to(point(to)));
    }

    fn AddBeziers(&self, curves: *const D2D1_BEZIER_SEGMENT, count: u32) {
        // SAFETY: the caller has this many curves.
        let curves = unsafe { std::slice::from_raw_parts(curves, count as usize) };
        for curve in curves {
            self.0.borrow_mut().curve_to(point(&curve.point1), point(&curve.point2), point(&curve.point3));
        }
    }

    fn EndFigure(&self, _: D2D1_FIGURE_END) {
        let mut pen = self.0.borrow_mut();
        let start = pen.start;
        pen.line_to(start);
    }

    fn Close(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(points: &[[f32; 2]]) -> Outline {
        let ends = points.iter().cycle().skip(1);
        Outline { lines: points.iter().zip(ends).map(|(&from, &to)| [from, to]).collect() }
    }

    #[test]
    fn fills() {
        let square = shape(&[[1.0, 1.0], [3.5, 1.0], [3.5, 3.0], [1.0, 3.0]]);
        let cover = square.fill(0.0, 0.0).unwrap();
        assert_eq!((cover.left, cover.top, cover.width, cover.height), (1, 1, 3, 2));
        assert_eq!(cover.values, [1.0, 1.0, 0.5, 1.0, 1.0, 0.5]);
        // The area does not depend on where the shape is or which way its outline goes.
        let triangle = [[0.3, 0.2], [7.9, 3.4], [2.6, 9.7]];
        let turned = [triangle[2], triangle[1], triangle[0]];
        let area = ((7.6 * 9.5 - 2.3 * 3.2) / 2.0_f32).abs();
        for (points, x) in [(triangle, 0.0), (triangle, 5.4), (turned, -3.7)] {
            let sum: f32 = shape(&points).fill(x, 0.3).unwrap().values.iter().sum();
            assert!((sum - area).abs() < 0.01, "{sum} instead of {area}");
        }
        assert!(Outline::default().fill(0.0, 0.0).is_none());
    }

    #[test]
    fn measures_distances() {
        let square = shape(&[[0.0, 0.0], [9.0, 0.0], [9.0, 9.0], [0.0, 9.0]]);
        let far = square.fill(0.0, 0.0).unwrap().distances(4);
        assert_eq!((far.left, far.top, far.width, far.height), (-4, -4, 17, 17));
        let at = |x: usize, y: usize| far.values[y * 17 + x];
        assert_eq!((at(8, 8), at(0, 8), at(8, 1)), (5.0, -4.0, -3.0));
        assert!((at(1, 0) + 5.0).abs() < 1e-3, "{}", at(1, 0));
        // An edge in the middle of the pixels.
        let half = shape(&[[0.0, 0.0], [9.5, 0.0], [9.5, 9.0], [0.0, 9.0]]).fill(0.0, 0.0).unwrap().distances(4);
        assert!(half.values[8 * half.width + 4 + 9].abs() < 1e-3);
    }
}
