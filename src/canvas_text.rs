//! Text nodes as the CLI writes them. The server owns the text: it turns `text_markdown`
//! (or `text_rich` HTML) into the stored formatted text, derives the plain `text`, and lays the
//! text out with the canvas's own fonts, so the box it returns is the one the canvas draws.
//! The CLI only sends the caller's Markdown under the field the server reads it from.

use serde_json::Value;

/// Prepare an `element.create` or `element.update` value for the server: on text, the caller's
/// `text` is Markdown and goes out as `text_markdown`. `text_rich` and `text_markdown` the caller
/// wrote are sent unchanged. An update does not know the element's type, so its `text` is always
/// sent as Markdown.
pub fn complete(action: &str, value: &mut Value) {
    let Some(fields) = value.as_object_mut() else {
        return;
    };
    let text_create =
        action == "element.create" && fields.get("type").is_some_and(|kind| kind == "text");
    if !(text_create || action == "element.update") {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_is_sent_as_markdown_for_the_server_to_lay_out() {
        let mut value = json!({"type": "text", "text": "**方案**说明", "layout": {"position": {"x": 1, "y": 2}}});
        complete("element.create", &mut value);
        assert_eq!(
            value,
            json!({"type": "text", "text_markdown": "**方案**说明", "layout": {"position": {"x": 1, "y": 2}}})
        );
    }

    #[test]
    fn caller_fields_win() {
        let original = json!({"type": "text", "text": "原文", "text_rich": "<p>原文</p>", "appearance": {"font_size": 32}});
        let mut value = original.clone();
        complete("element.create", &mut value);
        assert_eq!(value, original);

        let mut value = json!({"text": "原文", "text_markdown": "**新**"});
        complete("element.update", &mut value);
        assert_eq!(value, json!({"text": "原文", "text_markdown": "**新**"}));
    }

    #[test]
    fn only_text_changes() {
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
