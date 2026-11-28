use super::{linear, srgb, Pixels};
use image::{imageops, ImageBuffer, Rgba};
use std::borrow::Cow;

pub(super) fn patch(pixels: &Pixels, size: (u32, u32), radius: u32) -> (Cow<'_, Pixels>, u64) {
    let (image, cleaned) = if radius == 0 {
        (Cow::Borrowed(pixels), 0)
    } else {
        clean_edges(pixels, radius)
    };
    if image.dimensions() == size {
        (image, cleaned)
    } else {
        (Cow::Owned(resize(&image, size)), cleaned)
    }
}

fn neighbors(index: usize, width: usize, count: usize) -> impl Iterator<Item = usize> {
    let x = index % width;
    [
        (x > 0).then(|| index - 1),
        (x + 1 < width).then(|| index + 1),
        (index >= width).then(|| index - width),
        (index + width < count).then(|| index + width),
    ]
    .into_iter()
    .flatten()
}

/// Grow opaque edge colors only through pixels with visible coverage.
fn clean_edges(pixels: &Pixels, radius: u32) -> (Cow<'_, Pixels>, u64) {
    let data = pixels.as_raw();
    let width = pixels.width() as usize;
    let count = data.len() / 4;
    let alpha = |i| data[i * 4 + 3];
    let partial = |i| matches!(alpha(i), 1..=65534);
    let mut frontier = Vec::new();
    for i in (0..count).filter(|&i| partial(i)) {
        if let Some(opaque) = neighbors(i, width, count).find(|&j| alpha(j) == u16::MAX) {
            frontier.push((i, opaque));
        }
    }
    if frontier.is_empty() {
        return (Cow::Borrowed(pixels), 0);
    }
    let mut seen = vec![false; count];
    for &(i, _) in &frontier {
        seen[i] = true;
    }
    let mut cleaned = pixels.clone();
    let output = cleaned.as_mut();
    let mut changed = 0;
    let mut next = Vec::new();
    for distance in 1..=radius {
        for (i, seed) in frontier.drain(..) {
            let source = &data[seed * 4..seed * 4 + 3];
            let edge = &mut output[i * 4..i * 4 + 3];
            if edge != source {
                edge.copy_from_slice(source);
                changed += 1;
            }
            if distance < radius {
                for j in neighbors(i, width, count).filter(|&j| partial(j)) {
                    if !seen[j] {
                        seen[j] = true;
                        next.push((j, seed));
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        std::mem::swap(&mut frontier, &mut next);
    }
    (Cow::Owned(cleaned), changed)
}

fn resize(pixels: &Pixels, (width, height): (u32, u32)) -> Pixels {
    let unit = |value| f64::from(value) / f64::from(u16::MAX);
    // Filter premultiplied values in linear light so zero-alpha RGB contributes nothing.
    let linear_image = ImageBuffer::from_fn(pixels.width(), pixels.height(), |x, y| {
        let source = pixels.get_pixel(x, y);
        let a = unit(source[3]);
        Rgba([
            (linear(unit(source[0])) * a) as f32,
            (linear(unit(source[1])) * a) as f32,
            (linear(unit(source[2])) * a) as f32,
            a as f32,
        ])
    });
    let sized = imageops::resize(&linear_image, width, height, imageops::FilterType::Triangle);
    let quantize = |c: f64| (c.clamp(0.0, 1.0) * f64::from(u16::MAX)).round() as u16;
    ImageBuffer::from_fn(width, height, |x, y| {
        let p = sized.get_pixel(x, y);
        let a = f64::from(p[3]);
        let coverage = quantize(a);
        if coverage == 0 {
            return Rgba([0; 4]);
        }
        let channel = |i| quantize(srgb((f64::from(p[i]) / a).clamp(0.0, 1.0)));
        Rgba([channel(0), channel(1), channel(2), coverage])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizing_excludes_hidden_rgb_and_keeps_fractional_coverage() {
        let art = Pixels::from_raw(2, 1, vec![0, 65535, 0, 65535, 65535, 0, 65535, 0]).unwrap();
        assert_eq!(resize(&art, (1, 1)).get_pixel(0, 0).0, [0, 65535, 0, 32768]);
        let contrast =
            Pixels::from_raw(2, 1, vec![0, 0, 0, 65535, 65535, 65535, 65535, 65535]).unwrap();
        let [r, _, _, a] = resize(&contrast, (1, 1)).get_pixel(0, 0).0;
        assert_eq!(a, 65535);
        assert!((i32::from(r) - 48192).abs() <= 1);
    }

    #[test]
    fn defringe_stops_at_radius_and_transparent_gaps() {
        let colors = [
            [12000, 21000, 5000, 65535],
            [41000, 0, 40000, 32769],
            [41000, 0, 40000, 10001],
            [41000, 0, 40000, 0],
            [41000, 0, 40000, 33001],
        ];
        let pixels = Pixels::from_raw(5, 1, colors.concat()).unwrap();
        let (small, count) = clean_edges(&pixels, 1);
        assert_eq!(count, 1);
        assert_eq!(small.get_pixel(2, 0).0, colors[2]);
        let (wide, count) = clean_edges(&pixels, 4);
        assert_eq!(count, 2);
        assert_eq!(wide.get_pixel(0, 0).0, colors[0]);
        assert_eq!(wide.get_pixel(1, 0).0, [12000, 21000, 5000, 32769]);
        assert_eq!(wide.get_pixel(2, 0).0, [12000, 21000, 5000, 10001]);
        assert_eq!(wide.get_pixel(4, 0).0, colors[4]);
    }
}
