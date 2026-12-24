//! The little bit of matrix arithmetic that scenes need.

use std::ops::Mul;

/// A matrix for row vectors, the way Direct3D and the shaders use them: the last row moves things.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [[f32; 4]; 4]);

impl Default for Matrix {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Matrix {
    pub const IDENTITY: Self =
        Self([[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]);

    pub fn moved([x, y, z]: [f32; 3]) -> Self {
        let mut matrix = Self::IDENTITY;
        matrix.0[3] = [x, y, z, 1.0];
        matrix
    }

    pub fn scaled([x, y, z]: [f32; 3]) -> Self {
        Self([[x, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, z, 0.0], [0.0, 0.0, 0.0, 1.0]])
    }

    /// Turns around the three axes. The angles are in radians, and the order is the one of Wallpaper Engine.
    pub fn turned([x, y, z]: [f32; 3]) -> Self {
        let ((s1, c1), (s2, c2), (s3, c3)) = ((-z).sin_cos(), (-y).sin_cos(), (-x).sin_cos());
        Self([
            [c1 * c2, -c2 * s1, s2, 0.0],
            [c3 * s1 + c1 * s2 * s3, c1 * c3 - s1 * s2 * s3, -c2 * s3, 0.0],
            [s1 * s3 - c1 * c3 * s2, c1 * s3 + c3 * s1 * s2, c2 * c3, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    /// Scales first, then turns, then moves.
    pub fn placed(origin: [f32; 3], angles: [f32; 3], scale: [f32; 3]) -> Self {
        let mut matrix = Self::turned(angles);
        for (row, scale) in matrix.0.iter_mut().zip(scale) {
            row.iter_mut().for_each(|value| *value *= scale);
        }
        matrix.0[3] = [origin[0], origin[1], origin[2], 1.0];
        matrix
    }

    /// Shows what is between the edges, without making distant things smaller. The camera looks along -z. The depth is 1
    /// for the closest places and 0 for the ones farthest away, because small numbers can be told apart better.
    pub fn orthographic(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Self {
        let (width, height, depth) = (right - left, top - bottom, far - near);
        Self([
            [2.0 / width, 0.0, 0.0, 0.0],
            [0.0, 2.0 / height, 0.0, 0.0],
            [0.0, 0.0, 1.0 / depth, 0.0],
            [-(left + right) / width, -(top + bottom) / height, far / depth, 1.0],
        ])
    }

    /// `angle` is the height of the view in radians. The camera looks along -z. The depth is as in a flat view.
    pub fn perspective(angle: f32, aspect: f32, near: f32, far: f32) -> Self {
        let y = 1.0 / (angle / 2.0).tan();
        let depth = near / (far - near);
        Self([[y / aspect, 0.0, 0.0, 0.0], [0.0, y, 0.0, 0.0], [0.0, 0.0, depth, -1.0], [0.0, 0.0, far * depth, 0.0]])
    }

    pub fn look_at(eye: [f32; 3], center: [f32; 3], up: [f32; 3]) -> Self {
        let forward = normalize(subtract(center, eye));
        let side = normalize(cross(forward, up));
        let up = cross(side, forward);
        let mut matrix = Self::IDENTITY;
        for axis in 0..3 {
            matrix.0[axis] = [side[axis], up[axis], -forward[axis], 0.0];
        }
        matrix.0[3] = [-dot(side, eye), -dot(up, eye), dot(forward, eye), 1.0];
        matrix
    }

    pub fn transposed(&self) -> Self {
        Self(std::array::from_fn(|row| std::array::from_fn(|column| self.0[column][row])))
    }

    /// The matrix that undoes this one, or one without any effect when nothing can.
    pub fn inverse(&self) -> Self {
        // Gauss and Jordan: what turns this matrix into the identity turns the identity into the inverse.
        let mut from = self.0.map(|row| row.map(f64::from));
        let mut to = Self::IDENTITY.0.map(|row| row.map(f64::from));
        for column in 0..4 {
            let pivot = (column..4).max_by(|&a, &b| from[a][column].abs().total_cmp(&from[b][column].abs()));
            let pivot = pivot.expect("there is at least one row left");
            if from[pivot][column].abs() < 1e-30 {
                return Self::IDENTITY;
            }
            from.swap(column, pivot);
            to.swap(column, pivot);
            let scale = 1.0 / from[column][column];
            from[column].iter_mut().chain(&mut to[column]).for_each(|value| *value *= scale);
            for row in (0..4).filter(|&row| row != column) {
                let factor = from[row][column];
                for index in 0..4 {
                    from[row][index] -= factor * from[column][index];
                    to[row][index] -= factor * to[column][index];
                }
            }
        }
        Self(to.map(|row| row.map(|value| value as f32)))
    }

    /// Applies the matrix to a place, without the division that perspective needs.
    pub fn apply(&self, [x, y, z]: [f32; 3]) -> [f32; 4] {
        let rows = &self.0;
        std::array::from_fn(|column| x * rows[0][column] + y * rows[1][column] + z * rows[2][column] + rows[3][column])
    }

    /// Applies the matrix to a place.
    pub fn project(&self, place: [f32; 3]) -> [f32; 3] {
        let [x, y, z, w] = self.apply(place);
        [x / w, y / w, z / w]
    }

    /// Applies the matrix to a direction, which moving does not change.
    pub fn direct(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|column| x * self.0[0][column] + y * self.0[1][column] + z * self.0[2][column])
    }

    /// Takes the matrix apart into the values that [`Matrix::placed`] takes.
    pub fn parts(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let row = |index: usize| [self.0[index][0], self.0[index][1], self.0[index][2]];
        let mut scale = [0, 1, 2].map(|index| length(row(index)));
        if dot(cross(row(0), row(1)), row(2)) < 0.0 {
            scale[0] = -scale[0];
        }
        let part = |line: usize, column: usize| match scale[line] {
            0.0 => f32::from(u8::from(line == column)),
            scale => self.0[line][column] / scale,
        };
        (self.origin(), angles(part), scale)
    }

    pub fn origin(&self) -> [f32; 3] {
        [self.0[3][0], self.0[3][1], self.0[3][2]]
    }

    /// The same matrix, but with another origin.
    pub fn moved_to(mut self, [x, y, z]: [f32; 3]) -> Self {
        self.0[3] = [x, y, z, 1.0];
        self
    }
}

/// First the left matrix, then the right one.
impl Mul for Matrix {
    type Output = Self;

    fn mul(self, other: Self) -> Self {
        Self(std::array::from_fn(|row| {
            std::array::from_fn(|column| (0..4).map(|index| self.0[row][index] * other.0[index][column]).sum())
        }))
    }
}

/// The angles of a matrix that only turns, given by its parts.
fn angles(part: impl Fn(usize, usize) -> f32) -> [f32; 3] {
    let y = -part(0, 2).clamp(-1.0, 1.0).asin();
    if part(0, 2).abs() > 0.99999 {
        // The other two axes are the same one now.
        return [-part(2, 1).atan2(part(1, 1)), y, 0.0];
    }
    [part(1, 2).atan2(part(2, 2)), y, part(0, 1).atan2(part(0, 0))]
}

pub fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] + b[axis])
}

pub fn subtract(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] - b[axis])
}

pub fn times(a: [f32; 3], factor: f32) -> [f32; 3] {
    a.map(|value| value * factor)
}

pub fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

pub fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

/// Makes a direction one long. A direction without a length stays as it is.
pub fn normalize(a: [f32; 3]) -> [f32; 3] {
    let length = length(a);
    if length > 0.0 { times(a, 1.0 / length) } else { a }
}

pub fn mix(a: f32, b: f32, amount: f32) -> f32 {
    a + (b - a) * amount
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    fn close(a: [f32; 3], b: [f32; 3]) {
        assert!(length(subtract(a, b)) < 1e-4, "{a:?} is not {b:?}");
    }

    #[test]
    fn turns_and_moves() {
        close(Matrix::turned([0.0, 0.0, FRAC_PI_2]).project([1.0, 0.0, 0.0]), [0.0, 1.0, 0.0]);
        close(Matrix::turned([FRAC_PI_2, 0.0, 0.0]).project([0.0, 1.0, 0.0]), [0.0, 0.0, 1.0]);
        close(Matrix::turned([0.0, FRAC_PI_2, 0.0]).project([0.0, 0.0, 1.0]), [1.0, 0.0, 0.0]);
        let placed = Matrix::placed([10.0, 0.0, 0.0], [0.0, 0.0, FRAC_PI_2], [2.0, 1.0, 1.0]);
        close(placed.project([1.0, 0.0, 0.0]), [10.0, 2.0, 0.0]);
        close(placed.origin(), [10.0, 0.0, 0.0]);
        let steps =
            Matrix::scaled([2.0, 1.0, 1.0]) * Matrix::turned([0.0, 0.0, FRAC_PI_2]) * Matrix::moved([10.0, 0.0, 0.0]);
        close(steps.project([1.0, 3.0, 0.5]), placed.project([1.0, 3.0, 0.5]));
    }

    #[test]
    fn comes_apart() {
        let (origin, angles, scale) = ([1.0, 2.0, 3.0], [0.4, -0.7, 2.5], [2.0, 0.5, 3.0]);
        let parts = Matrix::placed(origin, angles, scale).parts();
        close(parts.0, origin);
        close(parts.1, angles);
        close(parts.2, scale);
        let steep = Matrix::turned([0.3, FRAC_PI_2, 0.2]);
        let again = Matrix::turned(steep.parts().1);
        close(again.project([1.0, 2.0, 3.0]), steep.project([1.0, 2.0, 3.0]));
    }

    #[test]
    fn undoes_itself() {
        let matrix = Matrix::placed([4.0, -5.0, 6.0], [0.3, -0.4, 1.2], [2.0, 3.0, 0.5]);
        let matrix = matrix * Matrix::perspective(0.9, 1.7, 0.1, 100.0);
        close(matrix.inverse().project(matrix.project([0.5, 0.6, -7.0])), [0.5, 0.6, -7.0]);
        assert_eq!(Matrix::scaled([0.0; 3]).inverse(), Matrix::IDENTITY);
    }

    #[test]
    fn projects() {
        let flat = Matrix::orthographic(0.0, 1920.0, 0.0, 1080.0, -10.0, 10.0);
        close(flat.project([1920.0, 0.0, 10.0]), [1.0, -1.0, 1.0]);
        close(flat.project([960.0, 540.0, -10.0]), [0.0, 0.0, 0.0]);
        let deep = Matrix::perspective(FRAC_PI_2, 2.0, 1.0, 10.0);
        close(deep.project([0.0, 1.0, -1.0]), [0.0, 1.0, 1.0]);
        close(deep.project([20.0, 0.0, -10.0]), [1.0, 0.0, 0.0]);
        let view = Matrix::look_at([5.0, 0.0, 0.0], [0.0; 3], [0.0, 1.0, 0.0]);
        close(view.project([0.0, 2.0, 0.0]), [0.0, 2.0, -5.0]);
    }
}
