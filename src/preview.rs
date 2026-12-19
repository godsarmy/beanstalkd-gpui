use gpui_kit::{component::ActiveTheme, prelude::FluentBuilder, *};
use std::fmt::Write;

const MAX_PREVIEW_CHARS: usize = 16_384;
const MAX_HEX_BYTES: usize = 1024;

pub struct Payload {
    bytes: Vec<u8>,
    pretty_json: Option<String>,
}

impl Payload {
    pub fn new(bytes: Vec<u8>) -> Self {
        let pretty_json = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|value| serde_json::to_string_pretty(&value).ok());
        Self { bytes, pretty_json }
    }

    pub fn text(&self) -> Option<&str> {
        std::str::from_utf8(&self.bytes).ok().filter(|text| {
            !text
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n'))
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn has_formatted_json(&self) -> bool {
        self.pretty_json.is_some()
    }
}

fn hex_preview(bytes: &[u8]) -> String {
    let mut text = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        if row > 0 {
            text.push('\n');
        }
        write!(text, "{:04x}", row * 16).expect("writing to a String cannot fail");
        for byte in chunk {
            write!(text, " {byte:02x}").expect("writing to a String cannot fail");
        }
    }
    text
}

fn payload_preview(payload: &str) -> (&str, bool) {
    match payload.char_indices().nth(MAX_PREVIEW_CHARS) {
        Some((end, _)) => (&payload[..end], true),
        None => (payload, false),
    }
}

pub fn payload_panel(id: &'static str, payload: &Payload, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .child(div().text_sm().child("Payload preview"))
        .child(payload_body(id, payload, false, cx))
}

pub fn payload_body(id: &'static str, payload: &Payload, raw: bool, cx: &App) -> Div {
    let original = payload.text();
    let bytes = payload.as_bytes();
    let text = if raw {
        None
    } else {
        payload.pretty_json.as_deref()
    }
    .or(original);
    let (text, truncated) = match text {
        Some(text) => {
            let (text, truncated) = payload_preview(text);
            (text.to_owned(), truncated)
        }
        None => {
            let length = bytes.len().min(MAX_HEX_BYTES);
            (hex_preview(&bytes[..length]), length < bytes.len())
        }
    };
    let theme = cx.theme();
    let content = if text.is_empty() {
        div()
            .font_family(theme.font_family.clone())
            .italic()
            .text_color(theme.muted_foreground)
            .child("Empty payload")
    } else {
        div()
            .font_family(theme.mono_font_family.clone())
            .child(text)
    };

    div()
        .flex()
        .flex_col()
        .gap_2()
        .when(original.is_none(), |panel| {
            panel.child(
                div()
                    .text_sm()
                    .child(format!("Binary payload · {} bytes", bytes.len())),
            )
        })
        .child(
            div()
                .id(id)
                .w_full()
                .max_h(px(220.))
                .overflow_y_scroll()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .p_2()
                .text_sm()
                .child(content),
        )
        .when(truncated, |panel| panel.child("Preview truncated."))
}

#[cfg(test)]
mod tests {
    use super::{MAX_PREVIEW_CHARS, Payload, hex_preview, payload_preview};

    #[test]
    fn formats_json_and_keeps_the_original_text() {
        let text = "  {\"items\":[true,123456789012345678901]}\r\n";
        let payload = Payload::new(text.as_bytes().to_vec());
        assert_eq!(payload.text(), Some(text));
        assert_eq!(
            payload.pretty_json.as_deref(),
            Some("{\n  \"items\": [\n    true,\n    123456789012345678901\n  ]\n}")
        );
    }

    #[test]
    fn previews_invalid_utf8_and_control_bytes_as_hex() {
        let bytes = [0, 0x0d, 0x0a, 0xff];
        let payload = Payload::new(bytes.to_vec());
        assert!(payload.text().is_none());
        assert_eq!(hex_preview(payload.as_bytes()), "0000 00 0d 0a ff");
        assert!(Payload::new(vec![0]).text().is_none());
    }

    #[test]
    fn preserves_text_and_line_breaks_within_the_limit() {
        let payload = "  line one\r\n  line two with 🫘\n";
        assert_eq!(payload_preview(payload), (payload, false));
        assert_eq!(payload_preview(""), ("", false));
    }

    #[test]
    fn truncates_only_after_a_complete_character() {
        let limit = "é".repeat(MAX_PREVIEW_CHARS);
        assert_eq!(payload_preview(&limit), (limit.as_str(), false));

        let longer = format!("{limit}🫘");
        assert_eq!(payload_preview(&longer), (limit.as_str(), true));
    }
}
