//! The statistics of a measurement.

/// The value that `percent` of the values are at or below (nearest rank).
/// None for no values.
pub fn percentile(values: &[f64], percent: f64) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (percent / 100.0 * sorted.len() as f64).ceil() as usize;
    sorted.get(rank.clamp(1, sorted.len().max(1)) - 1).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_percentiles_by_nearest_rank() {
        // 20 frame intervals: 18 on time, two late.
        let mut intervals = vec![16.7; 18];
        intervals.extend([40.0, 100.0]);
        intervals.reverse();

        assert_eq!(percentile(&intervals, 50.0), Some(16.7));
        assert_eq!(percentile(&intervals, 90.0), Some(16.7));
        assert_eq!(percentile(&intervals, 95.0), Some(40.0));
        assert_eq!(percentile(&intervals, 99.0), Some(100.0));
        assert_eq!(percentile(&intervals, 100.0), Some(100.0));
        assert_eq!(percentile(&[], 50.0), None);
    }
}
