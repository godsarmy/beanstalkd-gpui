const MAX_PREVIEW_CHARS: usize = 16_384;

pub fn payload_preview(payload: &str) -> (&str, bool) {
    match payload.char_indices().nth(MAX_PREVIEW_CHARS) {
        Some((end, _)) => (&payload[..end], true),
        None => (payload, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
