use gpui_kit::{
    base::{ElementExt, SelectableText, StyledExt, TextSelection, input::Copy},
    component::{
        ActiveTheme, Sizable, button::ButtonVariants, clipboard::Clipboard,
        scroll::ScrollableElement,
    },
    prelude::FluentBuilder,
    *,
};
use std::{cell::Cell, fmt::Write, rc::Rc, sync::Arc};

const MAX_PREVIEW_CHARS: usize = 16_384;
const MAX_HEX_BYTES: usize = 1024;

#[derive(Clone)]
pub struct Payload {
    bytes: Arc<[u8]>,
    pretty_json: Option<Arc<str>>,
}

impl Payload {
    pub fn new(bytes: Vec<u8>) -> Self {
        let pretty_json = serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|value| serde_json::to_string_pretty(&value).ok());
        Self {
            bytes: bytes.into(),
            pretty_json: pretty_json.map(Arc::from),
        }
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

#[derive(Default)]
pub struct BodyHeight(Rc<Cell<Pixels>>);

impl BodyHeight {
    pub fn preview_cap(&self, fallback: Pixels) -> Pixels {
        let measured = self.0.get();
        if measured > px(0.) {
            (measured / 2.).min(px(220.))
        } else {
            fallback
        }
    }

    pub fn measure(&self) -> impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static {
        let measured = self.0.clone();
        move |bounds, window, _| {
            if measured.replace(bounds.size.height) != bounds.size.height {
                window.on_next_frame(|window, _| window.refresh());
            }
        }
    }
}

#[derive(Default)]
pub struct Viewer {
    raw: Rc<Cell<bool>>,
    scroll: ScrollHandle,
}

impl Viewer {
    pub fn render(
        &self,
        id: impl Into<ElementId>,
        payload: &Payload,
        height: Pixels,
        cx: &App,
    ) -> Stateful<Div> {
        let raw = self.raw.clone();
        let mode = raw.get();
        let payload_to_copy = payload.clone();
        let mode_scroll = self.scroll.clone();
        div()
            .id(id)
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap_1()
                    .child(div().text_sm().font_semibold().child("Payload"))
                    .when(payload.has_formatted_json(), |row| {
                        row.child(
                            crate::button("payload-mode")
                                .ghost()
                                .label(if mode { "Formatted JSON" } else { "Raw" })
                                .on_click(move |_, window, _| {
                                    raw.set(!mode);
                                    mode_scroll.set_offset(point(px(0.), px(0.)));
                                    window.refresh();
                                }),
                        )
                    })
                    .when(payload.text().is_some(), |row| {
                        row.child(
                            div().ml_auto().child(
                                Clipboard::new("payload-copy")
                                    .small()
                                    .tooltip("Copy original text")
                                    .accessibility_label("Copy original text")
                                    .value_fn(move |_, _| {
                                        payload_to_copy.text().unwrap_or_default().to_owned().into()
                                    }),
                            ),
                        )
                    }),
            )
            .child(self.body(payload, mode, height, cx))
    }

    fn body(&self, payload: &Payload, raw: bool, height: Pixels, cx: &App) -> Div {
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
        let has_text = !text.is_empty();
        let content = if has_text {
            div()
                .font_family(theme.mono_font_family.clone())
                .cursor_text()
                .child(SelectableText::new(
                    ("payload-text", usize::from(raw)),
                    text,
                ))
                .contain_text_selection("payload-selection")
                .into_any_element()
        } else {
            div()
                .font_family(theme.font_family.clone())
                .italic()
                .text_color(theme.muted_foreground)
                .child("Empty payload")
                .into_any_element()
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
                    .relative()
                    .min_w_0()
                    .vertical_scrollbar(&self.scroll)
                    .child(
                        div()
                            .id("payload-body")
                            .w_full()
                            .max_h(height)
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .p_2()
                            .text_sm()
                            .pr_4()
                            .when(has_text, |body| {
                                body.focusable().on_action(|_: &Copy, window, cx| {
                                    let text = TextSelection::selected_text(window, cx);
                                    if text.is_empty() {
                                        cx.propagate();
                                    } else {
                                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    }
                                })
                            })
                            .child(content),
                    ),
            )
            .when(truncated, |panel| panel.child("Preview truncated."))
    }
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
