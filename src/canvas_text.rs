//! Canvas text as the Virse editor stores it: restricted HTML, its plain text, and a complete style.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde_json::{Map, Value, json};

const FONT_FAMILY: &str = r#""Inter Variable", "Noto Sans SC Variable", sans-serif"#;
const FONT_SIZE: f64 = 40.0;
const LEADING: f64 = 1.7;
const NO_BACKGROUND: &str = "transparent";
/// The editor keeps this much room around text on a filled card.
const CARD_PADDING: f64 = 40.0;
/// Text without a fixed width wraps here.
const MAX_WIDTH: f64 = 1200.0;
/// An empty node still shows a line to click into.
const EMPTY_WIDTH: f64 = 240.0;
/// Whitespace that only exists between preparing and parsing Markdown.
const HAIR_SPACE: char = '\u{200A}';

/// Formatted text for one canvas node.
#[derive(Debug, Default)]
pub struct CanvasText {
    pub html: String,
    lines: Vec<Line>,
}

#[derive(Debug, Default)]
struct Line {
    /// List indentation and marker, present in the plain text only.
    prefix: String,
    text: String,
    /// 1 to 3 for headings, 0 for body text.
    heading: u8,
    /// Space to the left and above, in body font sizes.
    indent: f64,
    gap: f64,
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

impl CanvasText {
    /// Headings, lists, bold, italic, strikethrough and links are kept; every line break stays a line break.
    pub fn from_markdown(source: &str) -> Self {
        let prepared = prepare(source);
        let mut writer = Writer::default();
        for event in Parser::new_ext(&prepared, Options::ENABLE_STRIKETHROUGH) {
            writer.event(event);
        }
        writer.text
    }

    /// Markup the caller already wrote is stored unchanged.
    pub fn from_html(html: &str) -> Self {
        let mut text = Self {
            html: html.to_owned(),
            lines: vec![Line::default()],
        };
        let mut rest = html;
        while let Some(start) = rest.find('<') {
            text.push_decoded(&rest[..start]);
            let Some(end) = rest[start..].find('>').map(|end| start + end) else {
                rest = &rest[start..];
                break;
            };
            let tag = rest[start + 1..end].to_ascii_lowercase();
            let name = tag
                .split(|c: char| c.is_whitespace() || c == '/')
                .find(|part| !part.is_empty())
                .unwrap_or_default();
            let last = text.lines.last_mut().expect("starts with a line");
            match name {
                "h1" | "h2" | "h3" if !tag.starts_with('/') => {
                    last.heading = name.as_bytes()[1] - b'0';
                }
                "p" | "div" | "h1" | "h2" | "h3" | "li" if tag.starts_with('/') => {
                    // `</p></li>` ends one line, not two; `<p><br></p>` is one blank line.
                    if !last.text.is_empty() || name != "li" {
                        text.lines.push(Line::default());
                    }
                }
                "br" if !rest[end + 1..].starts_with("</") => text.lines.push(Line::default()),
                _ => {}
            }
            rest = &rest[end + 1..];
        }
        text.push_decoded(rest);
        while text.lines.last().is_some_and(|line| line.text.is_empty()) {
            text.lines.pop();
        }
        text
    }

    fn push_decoded(&mut self, text: &str) {
        let text = text
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&nbsp;", " ")
            .replace("&amp;", "&");
        self.lines
            .last_mut()
            .expect("starts with a line")
            .text
            .push_str(&text);
    }

    pub fn plain(&self) -> String {
        self.lines
            .iter()
            .map(|line| format!("{}{}", line.prefix, line.text))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Estimated node size. The canvas only ever grows a node to its text, so a generous guess would leave a gap.
    pub fn size(&self, style: &Map<String, Value>, width: Option<f64>) -> (f64, f64) {
        let number = |key: &str, default: f64| {
            style
                .get(key)
                .and_then(Value::as_f64)
                .filter(|value| *value > 0.0)
                .unwrap_or(default)
        };
        let font = number("font_size", FONT_SIZE);
        let leading = number("line_height", font * LEADING) / font;
        let filled = style
            .get("background_color")
            .is_some_and(|color| color != NO_BACKGROUND);
        let padding = if filled { CARD_PADDING * 2.0 } else { 0.0 };
        let available = (width.unwrap_or(MAX_WIDTH) - padding).max(font);
        let (mut widest, mut height) = (0.0_f64, 0.0);
        for line in &self.lines {
            let (scale, leading) = line.scale(leading);
            let indent = line.indent * font;
            let room = (available - indent).max(font);
            let natural = line.text.chars().map(advance).sum::<f64>() * scale * font;
            // One spare pixel keeps the last word on its line.
            widest = widest.max((indent + natural.min(room)).ceil() + 1.0);
            height += line.gap * font + (natural / room).ceil().max(1.0) * scale * leading * font;
        }
        if self.lines.is_empty() {
            (widest, height) = (EMPTY_WIDTH, leading * font);
        }
        (width.unwrap_or(widest + padding), height.ceil() + padding)
    }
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

/// A complete style, since the server replaces it whole. Without `background_color` a node is an old dark card.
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
        ("line_height", json!((font * LEADING).round())),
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

/// Fill in what an `element.create` or `element.update` value leaves out, reading `text` as Markdown.
/// Fields the caller wrote are never replaced, except that `text` becomes the plain form of its Markdown.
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
    let string = |key: &str| fields.get(key).and_then(Value::as_str);
    let text = match (string("text"), string("text_rich")) {
        (_, Some(html)) => CanvasText::from_html(html),
        (Some(markdown), None) => CanvasText::from_markdown(markdown),
        (None, None) => CanvasText::default(),
    };
    if !text.html.is_empty() || fields.contains_key("text") {
        if fields.get("text_rich").is_none_or(Value::is_null) {
            fields.insert("text".into(), json!(text.plain()));
            fields.insert("text_rich".into(), json!(text.html));
        } else if fields.get("text").is_none_or(Value::is_null) {
            fields.insert("text".into(), json!(text.plain()));
        }
    }
    if !create {
        return;
    }
    let sized = fields
        .get("layout")
        .and_then(|layout| layout.get("size"))
        .is_some_and(|size| !size.is_null());
    let appearance = fields.entry("appearance").or_insert_with(|| json!({}));
    let Some(overrides) = appearance.as_object() else {
        return;
    };
    let style = style(Some(overrides), !sized);
    let (width, height) = text.size(&style, None);
    *appearance = Value::Object(style);
    let layout = fields.entry("layout").or_insert_with(|| json!({}));
    if let (false, Some(layout)) = (sized, layout.as_object_mut()) {
        layout.insert("size".into(), json!({"width": width, "height": height}));
    }
}

/// CommonMark rejects `**“重点”**后文` and `** 重点 **`, which people and models write all the time.
fn prepare(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        let mut rest = line;
        while let Some(open) = rest.find("**") {
            let before = rest[..open].chars().next_back();
            let body = &rest[open + 2..];
            let Some(close) = body.find("**") else { break };
            let (content, after) = (&body[..close], &body[close + 2..]);
            let trimmed = content.trim();
            if trimmed.is_empty()
                || before.is_some_and(|c| c == '*' || c == '\\')
                || content.starts_with('*')
                || content.ends_with(['*', '\\'])
                || after.starts_with('*')
            {
                // Leave `***both***`, escapes and bare asterisks to the parser.
                let taken = rest.len() - after.len();
                out.push_str(&rest[..taken]);
                rest = after;
                continue;
            }
            out.push_str(&rest[..open]);
            if before.is_some_and(|c| !c.is_whitespace()) {
                out.push(HAIR_SPACE);
            }
            out.push_str("**");
            out.push_str(trimmed);
            out.push_str("**");
            if after.chars().next().is_some_and(|c| !c.is_whitespace()) {
                out.push(HAIR_SPACE);
            }
            rest = after;
        }
        out.push_str(rest);
    }
    out
}

#[derive(Default)]
struct Writer {
    text: CanvasText,
    /// The closing tag of the block that is receiving text.
    open: Option<&'static str>,
    /// One entry per nested list: the next number, or `None` for bullets.
    lists: Vec<Option<u64>>,
    /// For each open link, whether its address was kept.
    links: Vec<bool>,
    /// The current list item has no text yet.
    item_is_new: bool,
}

impl Writer {
    fn event(&mut self, event: Event) {
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) | Event::Code(text) | Event::Html(text) => self.push(&text),
            Event::InlineHtml(html) => {
                if matches!(
                    html.to_ascii_lowercase().as_str(),
                    "<br>" | "<br/>" | "<br />"
                ) {
                    self.line_break();
                } else {
                    self.push(&html);
                }
            }
            Event::SoftBreak | Event::HardBreak => self.line_break(),
            Event::Rule => {
                self.begin(0);
                self.push("───");
                self.finish();
            }
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph | Tag::CodeBlock(_) | Tag::HtmlBlock => self.begin(0),
            Tag::Heading { level, .. } => self.begin(match level {
                HeadingLevel::H1 => 1,
                HeadingLevel::H2 => 2,
                _ => 3,
            }),
            Tag::List(start) => {
                self.finish();
                match start {
                    Some(from) if from != 1 => self.raw(&format!("<ol start=\"{from}\">")),
                    Some(_) => self.raw("<ol>"),
                    None => self.raw("<ul>"),
                }
                self.lists.push(start);
            }
            Tag::Item => {
                self.raw("<li><p>");
                self.open = Some("</p>");
                self.item_is_new = true;
                let depth = self.lists.len().saturating_sub(1);
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        *number += 1;
                        format!("{}.", *number - 1)
                    }
                    _ => "•".into(),
                };
                self.new_line(0, format!("{}{marker} ", "  ".repeat(depth)));
            }
            Tag::Strong => self.inline("<strong>"),
            Tag::Emphasis => self.inline("<em>"),
            Tag::Strikethrough => self.inline("<s>"),
            Tag::Link { dest_url, .. } => {
                let address = dest_url.to_ascii_lowercase();
                let keep = ["http://", "https://", "mailto:"]
                    .iter()
                    .any(|scheme| address.starts_with(scheme));
                if keep {
                    self.inline(&format!("<a href=\"{}\">", escape(&dest_url)));
                }
                self.links.push(keep);
            }
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            // A list item keeps one paragraph open for all of its text.
            TagEnd::Paragraph | TagEnd::CodeBlock | TagEnd::HtmlBlock | TagEnd::Heading(_)
                if self.lists.is_empty() =>
            {
                self.finish()
            }
            TagEnd::Item => {
                self.finish();
                self.raw("</li>");
            }
            TagEnd::List(ordered) => {
                self.lists.pop();
                self.raw(if ordered { "</ol>" } else { "</ul>" });
            }
            TagEnd::Strong => self.raw("</strong>"),
            TagEnd::Emphasis => self.raw("</em>"),
            TagEnd::Strikethrough => self.raw("</s>"),
            TagEnd::Link if self.links.pop() == Some(true) => self.raw("</a>"),
            _ => {}
        }
    }

    fn raw(&mut self, html: &str) {
        self.text.html.push_str(html);
    }

    fn inline(&mut self, html: &str) {
        if self.open.is_none() {
            self.begin(0);
        }
        self.raw(html);
    }

    fn begin(&mut self, heading: u8) {
        if self.open.is_some() {
            // The first paragraph of a list item is the one the item opened.
            if !self.item_is_new {
                self.line_break();
            }
            return;
        }
        let heading = if self.lists.is_empty() { heading } else { 0 };
        let (open, close) = match heading {
            1 => ("<h1>", "</h1>"),
            2 => ("<h2>", "</h2>"),
            3 => ("<h3>", "</h3>"),
            _ => ("<p>", "</p>"),
        };
        self.raw(open);
        self.open = Some(close);
        self.new_line(heading, "  ".repeat(self.lists.len()));
    }

    fn finish(&mut self) {
        let Some(close) = self.open.take() else {
            return;
        };
        // Code and HTML blocks end with a newline of their own.
        if self.text.html.ends_with("<br>") && self.last().text.is_empty() {
            self.text.html.truncate(self.text.html.len() - "<br>".len());
            self.text.lines.pop();
        }
        self.raw(close);
        self.item_is_new = false;
    }

    fn last(&mut self) -> &mut Line {
        self.text.lines.last_mut().expect("a block is open")
    }

    /// Spacing follows the editor's stylesheet.
    fn new_line(&mut self, heading: u8, prefix: String) {
        let mut line = Line {
            prefix,
            heading,
            ..Line::default()
        };
        line.indent = self
            .lists
            .iter()
            .map(|list| if list.is_some() { 1.5 } else { 1.2 })
            .sum();
        line.gap = match self.text.lines.last() {
            None => 0.0,
            Some(_) if heading > 0 => 0.5 * line.scale(LEADING).0,
            Some(previous) if previous.heading > 0 => 0.6,
            Some(previous) if !previous.prefix.is_empty() && !line.prefix.is_empty() => 0.2,
            Some(_) => 0.4,
        };
        self.text.lines.push(line);
    }

    fn line_break(&mut self) {
        if self.open.is_none() {
            return;
        }
        self.raw("<br>");
        let previous = self.last();
        let line = Line {
            prefix: " ".repeat(previous.prefix.chars().count()),
            heading: previous.heading,
            indent: previous.indent,
            ..Line::default()
        };
        self.text.lines.push(line);
    }

    fn push(&mut self, text: &str) {
        if self.open.is_none() {
            self.begin(0);
        }
        self.item_is_new = false;
        for (index, part) in text.replace(HAIR_SPACE, "").split('\n').enumerate() {
            if index > 0 {
                self.line_break();
            }
            self.raw(&escape(part));
            self.last().text.push_str(part);
        }
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn html(markdown: &str) -> String {
        CanvasText::from_markdown(markdown).html
    }

    #[test]
    fn markdown_keeps_its_structure() {
        let text = CanvasText::from_markdown(
            "# 夏季新品\n\n主视觉：**海边**、*清爽*\n第二行\n\n- 冰饮\n  1. 特写\n- [参考](https://virse.ai?a=1&b=2)\n\n3. 三\n4. 四",
        );
        assert_eq!(
            text.html,
            "<h1>夏季新品</h1><p>主视觉：<strong>海边</strong>、<em>清爽</em><br>第二行</p>\
             <ul><li><p>冰饮</p><ol><li><p>特写</p></li></ol></li>\
             <li><p><a href=\"https://virse.ai?a=1&amp;b=2\">参考</a></p></li></ul>\
             <ol start=\"3\"><li><p>三</p></li><li><p>四</p></li></ol>"
        );
        assert_eq!(
            text.plain(),
            "夏季新品\n主视觉：海边、清爽\n第二行\n• 冰饮\n  1. 特写\n• 参考\n3. 三\n4. 四"
        );
    }

    #[test]
    fn bold_next_to_chinese_punctuation_works() {
        assert_eq!(
            html("请看**“重点”**后文"),
            "<p>请看<strong>“重点”</strong>后文</p>"
        );
        assert_eq!(
            html("** 重点 **：说明"),
            "<p><strong>重点</strong>：说明</p>"
        );
        assert_eq!(html("***都要***"), "<p><em><strong>都要</strong></em></p>");
    }

    #[test]
    fn text_is_never_lost_or_run_as_markup() {
        assert_eq!(
            html("a<b & <script>x</script>"),
            "<p>a&lt;b &amp; &lt;script&gt;x&lt;/script&gt;</p>"
        );
        assert_eq!(html("[x](javascript:alert)"), "<p>x</p>");
        assert_eq!(html("`cargo test`"), "<p>cargo test</p>");
        assert_eq!(html("```\na\n  b\n```"), "<p>a<br>  b</p>");
        assert_eq!(
            html("- 一\n\n  二\n- # 三"),
            "<ul><li><p>一<br>二</p></li><li><p>三</p></li></ul>"
        );
        assert_eq!(
            html("100~200 元，300~400 元"),
            "<p>100~200 元，300~400 元</p>"
        );
        assert_eq!(html("~~旧价~~"), "<p><s>旧价</s></p>");
        assert_eq!(html(""), "");
    }

    #[test]
    fn written_html_is_kept() {
        let text = CanvasText::from_html(
            "<h1>标题</h1><p>a &lt; b</p><p><br></p><ul><li><p>一</p></li><li>二</li></ul>",
        );
        assert!(text.html.starts_with("<h1>标题</h1>"));
        assert_eq!(text.plain(), "标题\na < b\n\n一\n二");
        assert_eq!(text.lines[0].heading, 1);
    }

    #[test]
    fn size_follows_the_text() {
        let measure = |markdown: &str, width| {
            CanvasText::from_markdown(markdown).size(&style(None, true), width)
        };
        assert_eq!(measure("方案说明", None), (161.0, 68.0));
        assert_eq!(measure("一\n二", None).1, 136.0);
        assert_eq!(measure(&"字".repeat(60), None), (1201.0, 136.0));
        assert_eq!(measure(&"字".repeat(20), Some(400.0)), (400.0, 136.0));
        assert_eq!(measure("# 标题", None), (257.0, 154.0));
        assert_eq!(measure("", None), (240.0, 68.0));
        let card = style(json!({"background_color": "#26272A"}).as_object(), true);
        assert_eq!(
            CanvasText::from_markdown("方案说明").size(&card, None),
            (241.0, 148.0)
        );
    }

    #[test]
    fn created_text_gets_a_complete_style_and_size() {
        let mut value = json!({"type": "text", "text": "**方案**说明"});
        complete("element.create", &mut value);
        assert_eq!(value["text"], "方案说明");
        assert_eq!(value["text_rich"], "<p><strong>方案</strong>说明</p>");
        assert_eq!(value["appearance"]["background_color"], "transparent");
        assert_eq!(value["appearance"]["auto_width"], true);
        assert_eq!(
            value["layout"],
            json!({"size": {"width": 161.0, "height": 68.0}})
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
        assert_eq!(value["appearance"]["background_color"], "#F1EEE6");
        assert_eq!(value["appearance"]["line_height"], 34.0);
        assert_eq!(value["appearance"]["auto_width"], false);
        assert_eq!(value["layout"]["size"], json!({"width": 300, "height": 90}));
    }

    #[test]
    fn updates_change_only_the_text() {
        let mut value = json!({"text": "- 一"});
        complete("element.update", &mut value);
        assert_eq!(
            value,
            json!({"text": "• 一", "text_rich": "<ul><li><p>一</p></li></ul>"})
        );
        for (action, original) in [
            (
                "element.update",
                json!({"layout": {"position": {"x": 1, "y": 2}}}),
            ),
            ("element.create", json!({"type": "agent"})),
            ("group.update", json!({"title": "组"})),
            ("element.delete", json!({})),
        ] {
            let mut value = original.clone();
            complete(action, &mut value);
            assert_eq!(value, original, "{action}");
        }
    }
}
