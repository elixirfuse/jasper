//! Renders pen strokes as an SVG (port of the reference
//! `samsung-notes/drawing.ts` plus the shared `strokesToSvg` helper it
//! borrows from the ink-SVG module).

use super::parse::{SamsungStroke, StrokeKind};

/// Line width as a share of the stored pen size, measured against
/// Samsung's own PDF export. Samsung varies a pen's width with pressure
/// and speed, so a fountain pen's average comes out near half its size; a
/// highlighter, like a shape's line, draws at its full size.
const PEN_WIDTH: f64 = 0.45;
const HIGHLIGHTER_WIDTH: f64 = 1.0;
const PADDING: f64 = 10.0;

/// A page's strokes as an SVG, with highlighters beneath ink as Samsung
/// Notes draws them. `None` when nothing can be drawn.
pub fn drawing_to_svg(strokes: &[SamsungStroke]) -> Option<String> {
    let alpha = |stroke: &SamsungStroke| -> u32 { stroke.color >> 24 };
    let translucent: Vec<&SamsungStroke> = strokes
        .iter()
        .filter(|stroke| alpha(stroke) < 255)
        .collect();
    let mut ordered: Vec<&SamsungStroke> = translucent;
    ordered.extend(strokes.iter().filter(|stroke| alpha(stroke) >= 255));

    let svg_strokes: Vec<SvgStroke> = ordered
        .iter()
        .map(|stroke| {
            let is_translucent = alpha(stroke) < 255;
            SvgStroke {
                points: dedupe_consecutive(&stroke.points),
                color: format!("#{:06x}", stroke.color & 0xFFFFFF),
                width: match stroke.kind {
                    StrokeKind::Shape => stroke.size as f64,
                    StrokeKind::Pen => {
                        stroke.size as f64
                            * if is_translucent {
                                HIGHLIGHTER_WIDTH
                            } else {
                                PEN_WIDTH
                            }
                    }
                },
                opacity: alpha(stroke) as f64 / 255.0,
            }
        })
        .collect();
    strokes_to_svg(&svg_strokes)
}

fn dedupe_consecutive(points: &[super::parse::Point]) -> Vec<super::parse::Point> {
    let mut out = Vec::with_capacity(points.len());
    for (idx, point) in points.iter().enumerate() {
        if idx == 0 || point.x != points[idx - 1].x || point.y != points[idx - 1].y {
            out.push(*point);
        }
    }
    out
}

struct SvgStroke {
    points: Vec<super::parse::Point>,
    color: String,
    width: f64,
    opacity: f64,
}

fn strokes_to_svg(strokes: &[SvgStroke]) -> Option<String> {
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
        for point in &stroke.points {
            min_x = min_x.min(point.x);
            min_y = min_y.min(point.y);
            max_x = max_x.max(point.x);
            max_y = max_y.max(point.y);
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
            let point = stroke.points[0];
            paths.push(format!(
                "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{}\"{}/>",
                round(point.x - min_x + padding),
                round(point.y - min_y + padding),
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
            .map(|(index, point)| {
                format!(
                    "{} {} {}",
                    if index == 0 { "M" } else { "L" },
                    round(point.x - min_x + padding),
                    round(point.y - min_y + padding)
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
    format!("{:.2}", value)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}
