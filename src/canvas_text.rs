//! Text nodes as the CLI writes them. The server owns the text format: it turns `text_markdown`
//! (or `text_rich` HTML) into the stored formatted text and derives the plain `text` itself.
//! Here a new node only gets the editor's default style and a size that fits its text.

use serde_json::{Map, Value, json};

const FONT_FAMILY: &str = r#""Inter Variable", "Noto Sans SC Variable", sans-serif"#;
/// Body size of new text on the canvas, read next to a new 1024 px image.
const FONT_SIZE: f64 = 64.0;
const LEADING: f64 = 1.7;
const NO_BACKGROUND: &str = "transparent";
/// The editor keeps this much room around text on a filled card.
const CARD_PADDING: f64 = 40.0;
/// Text without a fixed width wraps after about 30 Chinese characters, never narrower than 1200.
fn max_width(font: f64) -> f64 {
    (font * 30.0).max(1200.0)
}
/// An empty node still shows a line to click into.
const EMPTY_WIDTH: f64 = 384.0;

/// Line height for a font size, as the editor computes it.
fn line_height(font: f64) -> f64 {
    (font * LEADING * 100.0).round() / 100.0
}

/// One visible line of the source, as far as sizing needs to know it.
#[derive(Debug, Default)]
struct Line {
    text: String,
    /// 1 to 3 for headings, 0 for body text.
    heading: u8,
    /// Starts a new paragraph rather than continuing one.
    paragraph: bool,
}

impl Line {
    /// Font size relative to body text, and line height relative to that font size.
    fn scale(&self, leading: f64) -> (f64, f64) {
        match self.heading {
            1 => (3.2, 1.2),
            2 => (1.6, 1.35),
            3 => (1.1, 1.5),
            _ => (1.0, leading),
        }
    }
}

/// Whether the server reads a stored or `text_rich` value as HTML rather than Markdown.
pub fn looks_like_html(source: &str) -> bool {
    let mut rest = source;
    while let Some(start) = rest.find('<') {
        rest = &rest[start + 1..];
        let name = rest.strip_prefix('/').unwrap_or(rest);
        if name.starts_with(|c: char| c.is_ascii_alphabetic()) && rest.contains('>') {
            return true;
        }
    }
    false
}

/// Markdown lines with heading markers and emphasis characters set aside. Only used for measuring.
fn markdown_lines(source: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut paragraph = false;
    for line in source.lines().map(str::trim) {
        if line.is_empty() {
            paragraph = !lines.is_empty();
            continue;
        }
        let hashes = line.chars().take_while(|c| *c == '#').count();
        let (heading, body) = match line[hashes..].strip_prefix(' ') {
            Some(body) if (1..=6).contains(&hashes) => (hashes.min(3) as u8, body.trim()),
            _ => (0, line),
        };
        lines.push(Line {
            text: body.chars().filter(|c| !"*_~`".contains(*c)).collect(),
            heading,
            paragraph,
        });
        paragraph = false;
    }
    lines
}

/// HTML lines without their tags. Only used for measuring.
fn html_lines(source: &str) -> Vec<Line> {
    let mut lines = vec![Line::default()];
    let mut rest = source;
    while let Some(start) = rest.find('<') {
        lines.last_mut().expect("starts with a line").text += &rest[..start];
        let Some(end) = rest[start..].find('>').map(|end| start + end) else {
            rest = &rest[start..];
            break;
        };
        let tag = rest[start + 1..end].to_ascii_lowercase();
        let name = tag
            .split(|c: char| c.is_whitespace() || c == '/')
            .find(|part| !part.is_empty())
            .unwrap_or_default();
        let closing = tag.starts_with('/');
        let last = lines.last_mut().expect("starts with a line");
        match name {
            "h1" | "h2" | "h3" if !closing => last.heading = name.as_bytes()[1] - b'0',
            "p" | "div" | "h1" | "h2" | "h3" | "li" if closing && !last.text.is_empty() => {
                lines.push(Line {
                    paragraph: true,
                    ..Line::default()
                });
            }
            "br" => lines.push(Line::default()),
            _ => {}
        }
        rest = &rest[end + 1..];
    }
    lines.last_mut().expect("starts with a line").text += rest;
    while lines.last().is_some_and(|line| line.text.is_empty()) {
        lines.pop();
    }
    lines
}

/// Estimated node size for Markdown or HTML text. The canvas only ever grows a node to its text,
/// so a generous guess would leave a gap.
pub fn size(
    source: &str,
    html: bool,
    style: &Map<String, Value>,
    width: Option<f64>,
) -> (f64, f64) {
    let number = |key: &str, default: f64| {
        style
            .get(key)
            .and_then(Value::as_f64)
            .filter(|value| *value > 0.0)
            .unwrap_or(default)
    };
    let font = number("font_size", FONT_SIZE);
    let leading = number("line_height", line_height(font)) / font;
    let filled = style
        .get("background_color")
        .is_some_and(|color| color != NO_BACKGROUND);
    let padding = if filled { CARD_PADDING * 2.0 } else { 0.0 };
    let available = (width.unwrap_or(max_width(font)) - padding).max(font);
    let lines = if html {
        html_lines(source)
    } else {
        markdown_lines(source)
    };
    let (mut widest, mut height) = (0.0_f64, 0.0);
    let mut previous: Option<&Line> = None;
    for line in &lines {
        let (scale, leading) = line.scale(leading);
        let room = available.max(font);
        let natural = line.text.chars().map(advance).sum::<f64>() * scale * font;
        // Spacing follows the editor's stylesheet.
        let gap = match previous {
            None => 0.0,
            Some(_) if line.heading > 0 => 0.5 * scale,
            Some(previous) if previous.heading > 0 => 0.6,
            Some(_) if line.paragraph => 0.4,
            Some(_) => 0.0,
        };
        // One spare pixel keeps the last word on its line.
        widest = widest.max(natural.min(room).ceil() + 1.0);
        height += gap * font + (natural / room).ceil().max(1.0) * scale * leading * font;
        previous = Some(line);
    }
    if lines.is_empty() {
        (widest, height) = (EMPTY_WIDTH, leading * font);
    }
    (width.unwrap_or(widest + padding), height.ceil() + padding)
}

/// Approximate glyph advance in ems: Chinese, Japanese, Korean and emoji fill the em box.
fn advance(c: char) -> f64 {
    match c {
        '\u{1100}'..='\u{11FF}' | '\u{2E80}'..='\u{FFEF}' | '\u{1F000}'.. => 1.0,
        ' ' => 0.28,
        'A'..='Z' => 0.68,
        '0'..='9' => 0.62,
        _ => 0.55,
    }
}

/// The editor's default style with the caller's overrides on top.
pub fn style(overrides: Option<&Map<String, Value>>, auto_width: bool) -> Map<String, Value> {
    let mut style = Map::new();
    let font = overrides
        .and_then(|value| value.get("font_size"))
        .and_then(Value::as_f64)
        .unwrap_or(FONT_SIZE);
    for (key, value) in [
        ("font_family", json!(FONT_FAMILY)),
        ("font_size", json!(font)),
        ("text_color", json!("#FFFFFF")),
        ("line_height", json!(line_height(font))),
        ("letter_spacing", json!(0)),
        ("text_align", json!("left")),
        ("vertical_align", json!("top")),
        ("background_color", json!(NO_BACKGROUND)),
        ("auto_width", json!(auto_width)),
    ] {
        style.insert(key.into(), value);
    }
    style.extend(overrides.cloned().unwrap_or_default());
    style
}

/// Prepare an `element.create` or `element.update` value for the server.
/// `text` is the caller's Markdown and goes out as `text_markdown`; `text_rich` and
/// `text_markdown` the caller wrote are sent unchanged. New text nodes also get the default
/// style and a size that fits their text, unless the caller set them.
pub fn complete(action: &str, value: &mut Value) {
    let Some(fields) = value.as_object_mut() else {
        return;
    };
    let create = action == "element.create";
    if !(create && fields.get("type").is_some_and(|kind| kind == "text")
        || action == "element.update")
    {
        return;
    }
    let has = |key: &str| fields.get(key).is_some_and(|value| !value.is_null());
    if !has("text_markdown")
        && !has("text_rich")
        && fields.get("text").is_some_and(Value::is_string)
    {
        let markdown = fields.remove("text").expect("checked above");
        fields.insert("text_markdown".into(), markdown);
    }
    if !create {
        return;
    }
    let string = |key: &str| fields.get(key).and_then(Value::as_str);
    let sized = fields
        .get("layout")
        .and_then(|layout| layout.get("size"))
        .is_some_and(|size| !size.is_null());
    // The server reads `text_rich` without tags as Markdown, as it does stored text.
    let (source, html) = match (string("text_markdown"), string("text_rich")) {
        (Some(markdown), _) => (markdown.to_owned(), false),
        (None, Some(rich)) => (rich.to_owned(), looks_like_html(rich)),
        (None, None) => (String::new(), false),
    };
    let appearance = fields.entry("appearance").or_insert_with(|| json!({}));
    let Some(overrides) = appearance.as_object() else {
        return;
    };
    let style = style(Some(overrides), !sized);
    let (width, height) = size(&source, html, &style, None);
    *appearance = Value::Object(style);
    let layout = fields.entry("layout").or_insert_with(|| json!({}));
    if let (false, Some(layout)) = (sized, layout.as_object_mut()) {
        layout.insert("size".into(), json!({"width": width, "height": height}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_follows_the_text() {
        // Proportions at 40 px, where every gap is a whole number.
        let body = style(json!({"font_size": 40}).as_object(), true);
        let measure = |source: &str, width| size(source, looks_like_html(source), &body, width);
        assert_eq!(measure("方案说明", None), (161.0, 68.0));
        assert_eq!(measure("**方案**说明", None), (161.0, 68.0));
        assert_eq!(measure("一\n二", None).1, 136.0);
        assert_eq!(measure("一\n\n二", None).1, 152.0);
        assert_eq!(measure(&"字".repeat(60), None), (1201.0, 136.0));
        assert_eq!(measure(&"字".repeat(20), Some(400.0)), (400.0, 136.0));
        assert_eq!(measure("# 标题", None), (257.0, 154.0));
        assert_eq!(measure("<h1>标题</h1>", None), (257.0, 154.0));
        assert_eq!(measure("<p>一</p><p>二</p>", None).1, 152.0);
        assert_eq!(measure("<p>一<br>二</p>", None).1, 136.0);
        assert_eq!(measure("", None), (384.0, 68.0));
        let card = style(
            json!({"font_size": 40, "background_color": "#26272A"}).as_object(),
            true,
        );
        assert_eq!(size("方案说明", false, &card, None), (241.0, 148.0));
    }

    #[test]
    fn html_is_told_apart_from_markdown() {
        assert!(looks_like_html("<p>a</p>"));
        assert!(looks_like_html("前文<br>后文"));
        assert!(!looks_like_html("a < b > c"));
        assert!(!looks_like_html("# 标题\n\n- **重点**"));
    }

    #[test]
    fn created_text_is_sent_as_markdown_with_style_and_size() {
        let mut value = json!({"type": "text", "text": "**方案**说明"});
        complete("element.create", &mut value);
        assert_eq!(value["text_markdown"], "**方案**说明");
        assert!(value.get("text").is_none());
        assert!(value.get("text_rich").is_none());
        assert_eq!(value["appearance"]["background_color"], "transparent");
        assert_eq!(value["appearance"]["auto_width"], true);
        // New text starts at 64 px, like text added on the canvas.
        assert_eq!(value["appearance"]["font_size"], 64.0);
        assert_eq!(value["appearance"]["line_height"], 108.8);
        assert_eq!(
            value["layout"],
            json!({"size": {"width": 257.0, "height": 109.0}})
        );
    }

    #[test]
    fn caller_fields_win() {
        let mut value = json!({
            "type": "text", "text": "原文", "text_rich": "<p>原文</p>",
            "appearance": {"font_size": 20, "background_color": "#F1EEE6"},
            "layout": {"position": {"x": 1, "y": 2}, "size": {"width": 300, "height": 90}},
        });
        complete("element.create", &mut value);
        assert_eq!(value["text"], "原文");
        assert_eq!(value["text_rich"], "<p>原文</p>");
        assert!(value.get("text_markdown").is_none());
        assert_eq!(value["appearance"]["background_color"], "#F1EEE6");
        assert_eq!(value["appearance"]["line_height"], 34.0);
        assert_eq!(value["appearance"]["auto_width"], false);
        assert_eq!(value["layout"]["size"], json!({"width": 300, "height": 90}));

        let mut value = json!({"text": "原文", "text_markdown": "**新**"});
        complete("element.update", &mut value);
        assert_eq!(value, json!({"text": "原文", "text_markdown": "**新**"}));
    }

    #[test]
    fn updates_change_only_the_text() {
        let mut value = json!({"text": "- 一"});
        complete("element.update", &mut value);
        assert_eq!(value, json!({"text_markdown": "- 一"}));
        for (action, original) in [
            (
                "element.update",
                json!({"layout": {"position": {"x": 1, "y": 2}}}),
            ),
            ("element.update", json!({"text": null})),
            ("element.create", json!({"type": "agent", "text": "x"})),
            ("group.update", json!({"title": "组"})),
            ("element.delete", json!({})),
        ] {
            let mut value = original.clone();
            complete(action, &mut value);
            assert_eq!(value, original, "{action}");
        }
    }
}
