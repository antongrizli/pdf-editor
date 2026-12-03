use image::RgbImage;

#[derive(Debug)]
pub(super) struct Grid {
    pub xs: Vec<f32>,
    pub ys: Vec<f32>,
}

#[derive(Clone, Copy)]
struct Rule {
    y: usize,
    left: usize,
    right: usize,
}

/// Find large ruled grids in an upright scan. Short text strokes and isolated
/// form rules do not qualify without continuous vertical boundaries.
pub(super) fn detect(image: &RgbImage) -> Vec<Grid> {
    let step = image.width().max(image.height()).div_ceil(800).max(1);
    let width = image.width().div_ceil(step) as usize;
    let height = image.height().div_ceil(step) as usize;
    if width < 30 || height < 30 {
        return Vec::new();
    }
    let mut ink = vec![false; width * height];
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel.0.iter().map(|&v| u16::from(v)).sum::<u16>() < 600 {
            ink[(y / step) as usize * width + (x / step) as usize] = true;
        }
    }
    let near = |x: usize, y: usize| {
        ((x.saturating_sub(1))..=(x + 1).min(width - 1)).any(|column| ink[y * width + column])
    };
    let mut rules: Vec<Rule> = Vec::new();
    for y in 1..height - 1 {
        let dark = |x| (y - 1..=y + 1).any(|row| ink[row * width + x]);
        let mut first = 0;
        let mut last: Option<usize> = None;
        let mut best = (0, 0);
        for x in (0..width).filter(|&x| dark(x)) {
            if last.is_none_or(|previous| x - previous > 4) {
                first = x;
            }
            last = Some(x);
            if x - first > best.1 - best.0 {
                best = (first, x);
            }
        }
        if best.1 - best.0 < width / 3 {
            continue;
        }
        if rules.last().is_some_and(|rule| y - rule.y <= 3) {
            let previous = rules.last_mut().unwrap();
            if best.1 - best.0 > previous.right - previous.left {
                *previous = Rule {
                    y,
                    left: best.0,
                    right: best.1,
                };
            }
        } else {
            rules.push(Rule {
                y,
                left: best.0,
                right: best.1,
            });
        }
    }
    let mut vertical = vec![0u16; width * (height + 1)];
    for y in 0..height {
        for x in 0..width {
            vertical[(y + 1) * width + x] = vertical[y * width + x] + u16::from(near(x, y));
        }
    }
    let mut grids = Vec::new();
    let mut start = 0;
    while start + 2 < rules.len() {
        let top = rules[start];
        let mut found = None;
        for end in (start + 2..rules.len().min(start + 101)).rev() {
            let bottom = rules[end];
            let span = bottom.y - top.y;
            if span < 16
                || rules[start..=end].iter().any(|rule| {
                    rule.left.abs_diff(top.left) > 6 || rule.right.abs_diff(top.right) > 6
                })
            {
                continue;
            }
            let mut columns = Vec::new();
            let mut previous = None;
            for x in top.left.saturating_sub(5)..=(top.right + 5).min(width - 1) {
                let count =
                    usize::from(vertical[(bottom.y + 1) * width + x] - vertical[top.y * width + x]);
                if count * 100 >= (span + 1) * 82 {
                    if previous.is_none_or(|last| x - last > 3) {
                        columns.push(x);
                    }
                    previous = Some(x);
                }
            }
            if (3..=25).contains(&columns.len())
                && columns[0].abs_diff(top.left) <= 6
                && columns.last().unwrap().abs_diff(top.right) <= 6
                && columns.windows(2).all(|pair| pair[1] - pair[0] >= 6)
                && rules[start..=end].windows(2).all(|pair| {
                    let first = pair[0].y;
                    let last = pair[1].y;
                    columns.iter().all(|&x| {
                        let count = usize::from(
                            vertical[(last + 1) * width + x] - vertical[first * width + x],
                        );
                        count * 100 >= (last - first + 1) * 65
                    })
                })
            {
                grids.push(Grid {
                    xs: columns
                        .into_iter()
                        .map(|x| x as f32 / width as f32)
                        .collect(),
                    ys: rules[start..=end]
                        .iter()
                        .map(|rule| rule.y as f32 / height as f32)
                        .collect(),
                });
                found = Some(end);
                break;
            }
        }
        start = found.map_or(start + 1, |end| end + 1);
    }
    grids
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn retains_empty_rows_and_rejects_unconnected_rules() {
        let mut image = RgbImage::from_pixel(300, 400, Rgb([255; 3]));
        for y in [110, 130, 160, 190, 220, 250] {
            for x in 30..=270 {
                image.put_pixel(x, y, Rgb([0; 3]));
            }
        }
        assert!(detect(&image).is_empty());
        for x in [30, 145, 270] {
            for y in 130..=250 {
                image.put_pixel(x, y, Rgb([0; 3]));
            }
        }
        let grids = detect(&image);
        assert_eq!(grids.len(), 1);
        assert_eq!(grids[0].xs.len(), 3);
        assert_eq!(grids[0].ys.len(), 5);
    }
}
