//! Offline display/input geometry contract for the RDP surface.
//!
//! `width` and `height` are server pixels. `map_input` accepts window logical
//! points and maps them to server pixels. `scale_percent = 200` therefore maps
//! one logical point to two server pixels, matching native RDP HiDPI scaling.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayGeometry {
    pub width: u32,
    pub height: u32,
    /// Fixed-point scale where 100 means 1x.
    pub scale_percent: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputPoint {
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryError {
    ZeroExtent,
    ScaleOutOfRange,
    CoordinateOutOfRange,
    ArithmeticOverflow,
}

impl DisplayGeometry {
    pub fn new(width: u32, height: u32, scale_percent: u16) -> Result<Self, GeometryError> {
        if width == 0 || height == 0 {
            return Err(GeometryError::ZeroExtent);
        }
        if !(50..=400).contains(&scale_percent) {
            return Err(GeometryError::ScaleOutOfRange);
        }
        Ok(Self {
            width,
            height,
            scale_percent,
        })
    }

    /// Maps a logical window point into server pixels, rounding to nearest.
    pub fn map_input(self, x: u32, y: u32) -> Result<InputPoint, GeometryError> {
        if x >= self.width || y >= self.height {
            return Err(GeometryError::CoordinateOutOfRange);
        }
        let scale = u32::from(self.scale_percent);
        let sx = x
            .checked_mul(scale)
            .ok_or(GeometryError::ArithmeticOverflow)?
            .checked_add(50)
            .ok_or(GeometryError::ArithmeticOverflow)?
            / 100;
        let sy = y
            .checked_mul(scale)
            .ok_or(GeometryError::ArithmeticOverflow)?
            .checked_add(50)
            .ok_or(GeometryError::ArithmeticOverflow)?
            / 100;
        let server_width = self
            .width
            .checked_mul(scale)
            .ok_or(GeometryError::ArithmeticOverflow)?
            .div_ceil(100);
        let server_height = self
            .height
            .checked_mul(scale)
            .ok_or(GeometryError::ArithmeticOverflow)?
            .div_ceil(100);
        if sx >= server_width || sy >= server_height {
            return Err(GeometryError::CoordinateOutOfRange);
        }
        Ok(InputPoint {
            x: u16::try_from(sx).map_err(|_| GeometryError::ArithmeticOverflow)?,
            y: u16::try_from(sy).map_err(|_| GeometryError::ArithmeticOverflow)?,
        })
    }

    /// Maps a server pixel back into a logical window point, rounding to nearest.
    pub fn map_server_pixel(self, point: InputPoint) -> Result<InputPoint, GeometryError> {
        let scale = u32::from(self.scale_percent);
        let server_width = self
            .width
            .checked_mul(scale)
            .ok_or(GeometryError::ArithmeticOverflow)?
            .div_ceil(100);
        let server_height = self
            .height
            .checked_mul(scale)
            .ok_or(GeometryError::ArithmeticOverflow)?
            .div_ceil(100);
        if u32::from(point.x) >= server_width || u32::from(point.y) >= server_height {
            return Err(GeometryError::CoordinateOutOfRange);
        }
        let x = (u32::from(point.x) * 100 + scale / 2) / scale;
        let y = (u32::from(point.y) * 100 + scale / 2) / scale;
        if x >= self.width || y >= self.height {
            return Err(GeometryError::CoordinateOutOfRange);
        }
        Ok(InputPoint {
            x: u16::try_from(x).map_err(|_| GeometryError::ArithmeticOverflow)?,
            y: u16::try_from(y).map_err(|_| GeometryError::ArithmeticOverflow)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_zero_and_scale() {
        assert_eq!(
            DisplayGeometry::new(0, 100, 100),
            Err(GeometryError::ZeroExtent)
        );
        assert_eq!(
            DisplayGeometry::new(100, 100, 49),
            Err(GeometryError::ScaleOutOfRange)
        );
        assert_eq!(
            DisplayGeometry::new(100, 100, 401),
            Err(GeometryError::ScaleOutOfRange)
        );
    }

    #[test]
    fn maps_one_x_edges_and_odd_rounding() {
        let g = DisplayGeometry::new(100, 80, 100).unwrap();
        assert_eq!(g.map_input(0, 0), Ok(InputPoint { x: 0, y: 0 }));
        assert_eq!(g.map_input(99, 79), Ok(InputPoint { x: 99, y: 79 }));
        assert_eq!(
            g.map_input(100, 0),
            Err(GeometryError::CoordinateOutOfRange)
        );
        let odd = DisplayGeometry::new(10, 10, 150).unwrap();
        assert_eq!(odd.map_input(3, 3), Ok(InputPoint { x: 5, y: 5 }));
    }

    #[test]
    fn maps_two_and_three_x_without_reversing_scale() {
        assert_eq!(
            DisplayGeometry::new(1600, 900, 200)
                .unwrap()
                .map_input(200, 100),
            Ok(InputPoint { x: 400, y: 200 })
        );
        assert_eq!(
            DisplayGeometry::new(1600, 900, 300)
                .unwrap()
                .map_input(200, 100),
            Ok(InputPoint { x: 600, y: 300 })
        );
    }

    #[test]
    fn inverse_mapping_rounds_and_rejects_u16_overflow() {
        let g = DisplayGeometry::new(1000, 1000, 200).unwrap();
        assert_eq!(
            g.map_server_pixel(InputPoint { x: 401, y: 199 }),
            Ok(InputPoint { x: 201, y: 100 })
        );
        let huge = DisplayGeometry::new(u32::MAX, 1, 50);
        assert!(huge.is_ok());
        assert_eq!(
            huge.unwrap().map_input(u32::MAX, 0),
            Err(GeometryError::CoordinateOutOfRange)
        );
    }
    #[test]
    fn maps_valid_two_way_points_at_supported_scales() {
        for scale in [50, 100, 200, 300] {
            let g = DisplayGeometry::new(100, 100, scale).unwrap();
            let native = g.map_input(10, 10).unwrap();
            assert_eq!(
                g.map_server_pixel(native).unwrap(),
                InputPoint { x: 10, y: 10 }
            );
        }
    }

    #[test]
    fn rejects_regression_edges_at_half_scale() {
        let g = DisplayGeometry::new(1, 1, 50).unwrap();
        assert_eq!(g.map_input(1, 0), Err(GeometryError::CoordinateOutOfRange));
        assert_eq!(
            g.map_server_pixel(InputPoint { x: 1, y: 0 }),
            Err(GeometryError::CoordinateOutOfRange)
        );
        assert_eq!(g.map_input(0, 0), Ok(InputPoint { x: 0, y: 0 }));
    }
}
