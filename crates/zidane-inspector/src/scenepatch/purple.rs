use super::{lab_pixel, Sample};
use image::{Luma, Rgba};
use serde::Serialize;

// A warm surface can pick up a visible pink cast while its b* remains positive.
// Accept red-violet hues with little yellow, and require a shift from the source.
pub(super) fn excess([_, a, b]: [f64; 3], [_, source_a, source_b]: [f64; 3]) -> Option<[f64; 2]> {
    let red = a - source_a;
    let blue = source_b - b;
    (a >= 6.0 && b <= 0.5 * a && red >= 6.0 && blue >= 6.0).then_some([red, blue])
}

#[derive(Clone, Default, Serialize)]
pub struct Drift {
    pub before_pixels: u64,
    pub after_pixels: u64,
    pub before_feathered_pixels: u64,
    pub after_feathered_pixels: u64,
    pub after_bounds: Option<Sample>,
    pub locally_corrected_pixels: u64,
}

impl Drift {
    pub(super) fn measure(
        &mut self,
        source: [f64; 3],
        before: &Rgba<u16>,
        after: &Rgba<u16>,
        [x, y]: [u32; 2],
        feathered: bool,
    ) -> Luma<u8> {
        let before = excess(lab_pixel(before), source).is_some();
        self.before_pixels += u64::from(before);
        self.before_feathered_pixels += u64::from(feathered && before);
        self.measure_after(source, after, [x, y], feathered)
    }

    pub(super) fn measure_after(
        &mut self,
        source: [f64; 3],
        after: &Rgba<u16>,
        [x, y]: [u32; 2],
        feathered: bool,
    ) -> Luma<u8> {
        let after = if let Some(after) = excess(lab_pixel(after), source) {
            self.after_pixels += 1;
            self.after_feathered_pixels += u64::from(feathered);
            let [left, top, width, height] = self.after_bounds.unwrap_or([x, y, 1, 1]);
            let (min_x, min_y) = (left.min(x), top.min(y));
            self.after_bounds = Some([
                min_x,
                min_y,
                (left + width).max(x + 1) - min_x,
                (top + height).max(y + 1) - min_y,
            ]);
            after[0].min(after[1]).min(40.0) / 40.0
        } else {
            0.0
        };
        Luma([(after * 255.0).round() as u8])
    }
}
