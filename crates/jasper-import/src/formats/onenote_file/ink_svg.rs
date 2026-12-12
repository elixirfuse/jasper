//! Renders ink strokes as an SVG (port of the reference `onenote/ink-svg`
//! helper the converter borrows).

const PADDING: f64 = 10.0;

/// A stroke as it is drawn into the SVG.
#[derive(Debug, Clone)]
pub(crate) struct SvgStroke {
    pub points: Vec<(f64, f64)>,
    pub color: String,
    pub width: f64,
    pub opacity: f64,
}

/// A stroke list's SVG, or `None` when nothing can be drawn.
pub(crate) fn strokes_to_svg(strokes: &[SvgStroke]) -> Option<String> {
    let drawable: Vec<&SvgStroke> = strokes
        .iter()
        .filter(|stroke| !stroke.points.is_empty())
        .collect();
    if drawable.is_empty() {
        return None;
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for stroke in &drawable {
        for &(x, y) in &stroke.points {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }

    let mut padding = PADDING;
    for stroke in &drawable {
        if stroke.width.is_finite() {
            padding = padding.max(stroke.width / 2.0);
        }
    }
    let width = max_x - min_x + padding * 2.0;
    let height = max_y - min_y + padding * 2.0;
    let mut paths: Vec<String> = Vec::new();

    for stroke in &drawable {
        let opacity_attr = if stroke.opacity < 1.0 {
            format!(" opacity=\"{:.2}\"", stroke.opacity)
        } else {
            String::new()
        };

        if stroke.points.len() == 1 {
            let (x, y) = stroke.points[0];
            paths.push(format!(
                "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{}\"{}/>",
                round(x - min_x + padding),
                round(y - min_y + padding),
                round(stroke.width / 2.0),
                stroke.color,
                opacity_attr
            ));
            continue;
        }

        let path_data = stroke
            .points
            .iter()
            .enumerate()
            .map(|(index, &(x, y))| {
                format!(
                    "{} {} {}",
                    if index == 0 { "M" } else { "L" },
                    round(x - min_x + padding),
                    round(y - min_y + padding)
                )
            })
            .collect::<Vec<_>>()
            .join(" ");

        paths.push(format!(
            "<path d=\"{}\" stroke=\"{}\" stroke-width=\"{}\" fill=\"none\" stroke-linecap=\"round\" stroke-linejoin=\"round\"{}/>",
            path_data,
            stroke.color,
            round(stroke.width),
            opacity_attr
        ));
    }

    Some(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\">{}</svg>",
        round(width),
        round(height),
        round(width),
        round(height),
        paths.join("\n")
    ))
}

/// Hundredths of a unit are finer than any screen shows; rendered the way
/// a JS number stringifies (no trailing zeros).
fn round(value: f64) -> String {
    let value = (value * 100.0).round() / 100.0;
    if value == value.trunc() {
        return format!("{}", value as i64);
    }
    format!("{value:.2}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}
