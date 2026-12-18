use gpui_kit::{component::ActiveTheme, prelude::FluentBuilder, *};

const MAX_PREVIEW_CHARS: usize = 16_384;

fn payload_preview(payload: &str) -> (&str, bool) {
    match payload.char_indices().nth(MAX_PREVIEW_CHARS) {
        Some((end, _)) => (&payload[..end], true),
        None => (payload, false),
    }
}

pub fn payload_panel(id: &'static str, payload: &str, cx: &App) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .child(div().text_sm().child("Payload preview"))
        .child(payload_body(id, payload, cx))
}

pub fn payload_body(id: &'static str, payload: &str, cx: &App) -> Div {
    let (text, truncated) = payload_preview(payload);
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
            .child(text.to_owned())
    };

    div()
        .flex()
        .flex_col()
        .gap_2()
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
    use super::{MAX_PREVIEW_CHARS, payload_preview};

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
