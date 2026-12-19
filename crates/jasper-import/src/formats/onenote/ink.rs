//! InkML (Ink Markup Language) to SVG, best effort (port of the reference
//! `onenote/inkml.ts` + `onenote/ink-svg.ts`).
//!
//! The crate has no XML dependency, so this is a flat tag scanner over the
//! InkML subset OneNote emits (`brush`/`brushProperty`/`trace` elements,
//! with or without the `inkml:` prefix). It is an iterative scan with a
//! hard step budget — never a recursive descent — so a hostile page's ink
//! data cannot overflow the stack or spin the importer.

/// Upper bound on scan work per InkML document.
const MAX_STEPS: usize = 200_000;
/// Upper bound on strokes kept from one document.
const MAX_TRACES: usize = 5_000;
/// Upper bound on coordinate points kept per trace.
const MAX_COORDS_PER_TRACE: usize = 10_000;
/// Upper bound on coordinate points kept across all traces in one document.
const MAX_TOTAL_COORDS: usize = 200_000;
/// Upper bound on tracked open elements. Every close tag scans this stack,
/// so unbounded it made `<a>` x N then `</b>` x N cost N^2 compares (40k
/// pairs took 4 s in release). OneNote ink nests three or four deep.
const MAX_OPEN_ELEMENTS: usize = 256;

const INKML_NAMESPACE_HINTS: [&str; 2] = ["inkml:ink", "ink"];

#[derive(Debug, Clone)]
struct Brush {
    color: String,
    width: f64,
    height: f64,
    transparency: f64,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            color: "#000000".to_string(),
            width: 70.0,
            height: 70.0,
            transparency: 0.0,
        }
    }
}

#[derive(Debug)]
struct Trace {
    coords: Vec<Vec<f64>>,
    brush: Brush,
}

/// Strip anything after the closing `ink` tag: the ink body can carry
/// MIME boundary markers behind it.
fn clean_inkml_content(inkml_content: &str) -> &str {
    for closing in INKML_NAMESPACE_HINTS.iter().map(|tag| format!("</{tag}>")) {
        if let Some(at) = inkml_content.find(&closing) {
            return &inkml_content[..at + closing.len()];
        }
    }
    inkml_content
}

/// The strokes and brushes of one InkML document.
struct Parsed {
    traces: Vec<Trace>,
}

/// One flat pass over the tag stream. Elements nest, so an open-element
/// stack tracks which brush/trace a text run belongs to; the scan itself
/// never recurses.
fn parse_inkml(content: &str) -> Option<Parsed> {
    let mut brushes: std::collections::HashMap<String, Brush> = std::collections::HashMap::new();
    let mut traces: Vec<(Option<String>, Option<String>, String)> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut open_brush: Option<(String, Brush)> = None;
    let mut open_trace: Option<usize> = None;

    let bytes = content.as_bytes();
    let mut i = 0;
    let mut steps = 0usize;
    while i < content.len() {
        steps += 1;
        if steps > MAX_STEPS {
            return None;
        }
        if bytes[i] != b'<' {
            let next = content[i..]
                .find('<')
                .map(|at| i + at)
                .unwrap_or(content.len());
            if let Some(trace_at) = open_trace {
                traces[trace_at].2.push_str(&content[i..next]);
            }
            i = next;
            continue;
        }

        if content[i..].starts_with("<!--") || content[i..].starts_with("<?") {
            match content[i..].find('>') {
                Some(at) => {
                    i += at + 1;
                    continue;
                }
                None => break,
            }
        }

        if content[i..].starts_with("</") {
            let Some(gt) = content[i..].find('>') else {
                break;
            };
            let name = local_name(&content[i + 2..i + gt]);
            match name.as_str() {
                "brush" => {
                    if let Some((id, brush)) = open_brush.take() {
                        brushes.entry(id).or_insert(brush);
                    }
                }
                "trace" => open_trace = None,
                _ => {}
            }
            // Pop one matching open element if the stack holds it.
            if let Some(at) = stack.iter().rposition(|open| *open == name) {
                stack.truncate(at);
            }
            i += gt + 1;
            continue;
        }

        // An open tag: name, attributes, self-closing marker.
        let (tag_body, self_closing) = split_tag_body(&content[i + 1..]);
        let name = local_name(tag_body);
        let attributes = parse_attributes(tag_body);

        match name.as_str() {
            "brush" => {
                let id = attribute(&attributes, "xml:id")
                    .or_else(|| attribute(&attributes, "id"))
                    .unwrap_or_default();
                open_brush = Some((id, Brush::default()));
            }
            "brushProperty" => {
                if let Some((_, brush)) = open_brush.as_mut() {
                    let prop_name = attribute(&attributes, "name").unwrap_or_default();
                    let value = attribute(&attributes, "value").unwrap_or_default();
                    match prop_name.as_str() {
                        "color" if is_valid_svg_hex_color(&value) => brush.color = value,
                        "width" => brush.width = value.parse().unwrap_or(brush.width),
                        "height" => brush.height = value.parse().unwrap_or(brush.height),
                        "transparency" => {
                            brush.transparency = value.parse().unwrap_or(brush.transparency)
                        }
                        _ => {}
                    }
                }
            }
            "trace" if traces.len() < MAX_TRACES => {
                let id = attribute(&attributes, "xml:id").or_else(|| attribute(&attributes, "id"));
                let mut brush_ref = attribute(&attributes, "brushRef").unwrap_or_default();
                if let Some(stripped) = brush_ref.strip_prefix('#') {
                    brush_ref = stripped.to_string();
                }
                traces.push((id, Some(brush_ref), String::new()));
                open_trace = Some(traces.len() - 1);
            }
            _ => {}
        }

        if self_closing {
            if name == "brush" {
                if let Some((id, brush)) = open_brush.take() {
                    brushes.entry(id).or_insert(brush);
                }
            } else if name == "trace" {
                open_trace = None;
            }
        } else if stack.len() < MAX_OPEN_ELEMENTS {
            stack.push(name);
        }

        // '<' + body + '>', plus the '/' `split_tag_body` stripped from a
        // self-closing body; without it the '>' leaked into trace text.
        i += tag_body.len() + 1 + 1 + usize::from(self_closing);
    }

    // Resolve brush references after the whole document is known.
    let mut remaining_coords = MAX_TOTAL_COORDS;
    let resolved: Vec<Trace> = traces
        .into_iter()
        .map(|(_id, brush_ref, text)| {
            let brush = brush_ref
                .as_deref()
                .and_then(|reference| brushes.get(reference).cloned())
                .unwrap_or_default();
            let coords = parse_coords_capped(&text, remaining_coords.min(MAX_COORDS_PER_TRACE));
            remaining_coords = remaining_coords.saturating_sub(coords.len());
            Trace { coords, brush }
        })
        .collect();

    Some(Parsed { traces: resolved })
}

/// The tag's text up to (excluding) `>`; the trailing `/` reports
/// self-closing. Assumes the caller checked the tag is not a comment or
/// processing instruction.
fn split_tag_body(rest: &str) -> (&str, bool) {
    let end = match rest.find('>') {
        Some(at) => at,
        None => rest.len(),
    };
    let body = &rest[..end];
    if let Some(without_slash) = body.strip_suffix('/') {
        (without_slash, true)
    } else {
        (body, false)
    }
}

/// The element name with any namespace prefix removed.
fn local_name(tag_body: &str) -> String {
    let raw: String = tag_body
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '/')
        .collect();
    match raw.rsplit_once(':') {
        Some((_, local)) => local.to_string(),
        None => raw,
    }
}

/// `key="value"` / `key='value'` pairs in a tag body (name excluded).
fn parse_attributes(tag_body: &str) -> Vec<(String, String)> {
    let mut attributes = Vec::new();
    let bytes = tag_body.as_bytes();
    let mut i = 0;
    let mut steps = 0usize;
    while i < tag_body.len() {
        steps += 1;
        if steps > MAX_STEPS {
            break;
        }
        // Attribute names start after the tag name / previous attribute.
        while i < tag_body.len() && !bytes[i].is_ascii_alphabetic() {
            if bytes[i] == b':' {
                i += 1;
                continue;
            }
            i += 1;
        }
        if i >= tag_body.len() {
            break;
        }
        let name_start = i;
        while i < tag_body.len()
            && (bytes[i].is_ascii_alphanumeric()
                || bytes[i] == b':'
                || bytes[i] == b'-'
                || bytes[i] == b'_')
        {
            i += 1;
        }
        let name = &tag_body[name_start..i];
        while i < tag_body.len() && (bytes[i] == b' ' || bytes[i] == b'=') {
            i += 1;
        }
        if i >= tag_body.len() {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        i += 1;
        let value_start = i;
        while i < tag_body.len() && bytes[i] != quote {
            i += 1;
        }
        let value = &tag_body[value_start..i];
        if i < tag_body.len() {
            i += 1; // closing quote
        }
        attributes.push((name.to_string(), value.to_string()));
    }
    attributes
}

fn attribute(attributes: &[(String, String)], name: &str) -> Option<String> {
    attributes
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

/// Trace text: comma-separated groups of space-separated numbers, each
/// group at least (x, y). Fractional values scale up for precision.
#[cfg(test)]
fn parse_coords(text: &str) -> Vec<Vec<f64>> {
    parse_coords_capped(text, MAX_COORDS_PER_TRACE)
}

fn parse_coords_capped(text: &str, max_points: usize) -> Vec<Vec<f64>> {
    if max_points == 0 {
        return Vec::new();
    }
    let flattened = text.replace('\n', "");
    let mut coords = Vec::new();
    for group in flattened.split(',') {
        if coords.len() >= max_points {
            break;
        }
        let mut point = Vec::new();
        for part in group.split(' ') {
            if point.len() >= 16 {
                break;
            }
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Ok(number) = part.parse::<f64>() {
                if number.fract() == 0.0 {
                    point.push(number.round());
                } else {
                    point.push((number * 10_000.0).round());
                }
            }
        }
        if point.len() >= 2 {
            coords.push(point);
        }
    }
    coords
}

/// InkML content as an SVG drawing, or `None` when it holds no strokes.
pub(crate) fn inkml_to_svg(inkml_content: &str) -> Option<String> {
    if inkml_content.trim().is_empty() {
        return None;
    }
    let parsed = parse_inkml(clean_inkml_content(inkml_content))?;
    let strokes: Vec<SvgStroke> = parsed
        .traces
        .iter()
        .map(|trace| SvgStroke {
            points: trace
                .coords
                .iter()
                .map(|point| (point[0], point[1]))
                .collect(),
            color: trace.brush.color.clone(),
            // Ignore the himetric-to-pixels conversion; it seems to match
            // best one to one.
            width: trace.brush.width,
            opacity: 1.0 - trace.brush.transparency,
        })
        .collect();
    strokes_to_svg(&strokes)
}

// ---------------------------------------------------------------------------
// SVG rendering (the reference `ink-svg.ts`)
// ---------------------------------------------------------------------------

const PADDING: f64 = 10.0;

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
/// the shortest-round-trip decimal form does.
fn round(value: f64) -> String {
    let scaled = (value * 100.0).round() / 100.0;
    let mut text = format!("{scaled:.2}");
    if text.contains('.') {
        text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    text
}

/// Only allow safe hex colors (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`) in SVG attributes.
fn is_valid_svg_hex_color(value: &str) -> bool {
    let Some(hex) = value.strip_prefix('#') else {
        return false;
    };
    matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_a_basic_trace() {
        let inkml = r##"<inkml:ink xmlns:inkml="http://www.w3.org/2003/InkML">
            <inkml:brush xml:id="b1">
                <inkml:brushProperty name="color" value="#ff0000"/>
                <inkml:brushProperty name="width" value="4"/>
            </inkml:brush>
            <inkml:trace xml:id="t1" brushRef="#b1">0 0,10 5,20 10</inkml:trace>
        </inkml:ink>"##;
        let svg = inkml_to_svg(inkml).unwrap();
        assert!(
            svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""),
            "{svg}"
        );
        assert!(svg.contains("stroke=\"#ff0000\""), "{svg}");
        assert!(svg.contains("stroke-width=\"4\""), "{svg}");
        assert!(svg.contains("M 10 10 L 20 15 L 30 20"), "{svg}");
    }

    #[test]
    fn nothing_to_draw_is_none() {
        assert_eq!(inkml_to_svg(""), None);
        assert_eq!(inkml_to_svg("   \n"), None);
        assert_eq!(inkml_to_svg("<inkml:ink></inkml:ink>"), None);
    }

    #[test]
    fn boundary_markers_behind_the_close_tag_are_ignored() {
        let inkml = "--boundary\n<ink><trace>1 1,2 2</trace></ink>\n--boundary--\n";
        let svg = inkml_to_svg(inkml).unwrap();
        assert!(svg.contains("<path"), "{svg}");
    }

    #[test]
    fn single_points_render_as_circles() {
        let svg = inkml_to_svg("<ink><trace brushRef=\"nope\">5 5</trace></ink>").unwrap();
        assert!(svg.contains("<circle"), "{svg}");
    }

    #[test]
    fn space_comma_groups_parse_like_the_reference() {
        // The reference splits on commas, then on spaces within each
        // group, and keeps the groups with two or more numbers — so a
        // `x,y x,y` trace yields its middle group alone.
        let coords = parse_coords("1,1 2,2");
        assert_eq!(coords, vec![vec![1.0, 2.0]]);
    }

    #[test]
    fn fractional_coordinates_scale_up() {
        // Whole numbers stay put; fractions scale up for precision.
        let coords = parse_coords("0.5 1,3 4.25 7");
        assert_eq!(coords.len(), 2);
        assert_eq!(coords[0], vec![5000.0, 1.0]);
        assert_eq!(coords[1], vec![3.0, 42500.0, 7.0]);
    }
}
