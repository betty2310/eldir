//! Where a satellite is on a sky plot.

/// The place of a satellite on a sky plot of radius 1 with its center at
/// (0, 0). North is up, east is right, and `y` grows down as on the screen.
/// The zenith is the center and the horizon is the edge.
pub fn sky_position(azimuth_deg: f32, elevation_deg: f32) -> (f32, f32) {
    let radius = (90.0 - elevation_deg.clamp(0.0, 90.0)) / 90.0;
    let azimuth = azimuth_deg.to_radians();
    (radius * azimuth.sin(), -radius * azimuth.cos())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_near(actual: (f32, f32), expected: (f32, f32)) {
        let error = (actual.0 - expected.0)
            .abs()
            .max((actual.1 - expected.1).abs());
        assert!(error < 1e-6, "{actual:?} is not {expected:?}");
    }

    #[test]
    fn puts_north_up_east_right_and_the_zenith_in_the_center() {
        assert_near(sky_position(0.0, 0.0), (0.0, -1.0));
        assert_near(sky_position(90.0, 0.0), (1.0, 0.0));
        assert_near(sky_position(180.0, 45.0), (0.0, 0.5));
        assert_near(sky_position(270.0, 60.0), (-1.0 / 3.0, 0.0));
        assert_near(sky_position(123.0, 90.0), (0.0, 0.0));
        // A satellite below the horizon stays on the edge.
        assert_near(sky_position(90.0, -5.0), (1.0, 0.0));
    }
}
