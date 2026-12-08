use bytes::{Buf, BytesMut};

/// A single decoded Server-Sent Event frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseFrame {
    pub event: Option<String>,
    pub data: String,
    pub id: Option<String>,
    pub retry: Option<u64>,
}

/// Event yielded by the incremental SSE parser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseEvent {
    Frame(SseFrame),
    Comment(String),
}

/// Zero-copy-friendly incremental SSE parser backed by `BytesMut`.
/// Buffers raw bytes until full line boundaries so multi-byte UTF-8 characters split
/// across arbitrary TCP chunks are never corrupted.
#[derive(Debug, Default)]
pub struct SseParser {
    buf: BytesMut,
    event_type: Option<String>,
    data_lines: Vec<String>,
    last_id: Option<String>,
    retry: Option<u64>,
    has_fields: bool,
    bom_checked: bool,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds an arbitrary chunk of bytes and returns all complete SSE events parsed so far.
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        if !self.bom_checked && self.buf.len() >= 3 {
            self.bom_checked = true;
            if self.buf.starts_with(b"\xEF\xBB\xBF") {
                self.buf.advance(3);
            }
        }

        let mut events = Vec::new();
        while let Some(newline_pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes = self.buf.split_to(newline_pos + 1);
            // Strip trailing '\n' and optional '\r'.
            if line_bytes.last() == Some(&b'\n') {
                line_bytes.truncate(line_bytes.len() - 1);
            }
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.truncate(line_bytes.len() - 1);
            }
            let line = String::from_utf8_lossy(&line_bytes);
            self.process_line(&line, &mut events);
        }
        events
    }

    /// Flushes any trailing incomplete line or open frame at stream EOF.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.buf.is_empty() {
            if !self.bom_checked {
                self.bom_checked = true;
                if self.buf.starts_with(b"\xEF\xBB\xBF") {
                    self.buf.advance(3);
                }
            }
            if !self.buf.is_empty() {
                let mut tail = self.buf.split();
                if tail.last() == Some(&b'\r') {
                    tail.truncate(tail.len() - 1);
                }
                let line = String::from_utf8_lossy(&tail);
                self.process_line(&line, &mut events);
            }
        }
        self.dispatch_frame(&mut events);
        events
    }

    fn process_line(&mut self, line: &str, events: &mut Vec<SseEvent>) {
        if line.is_empty() {
            self.dispatch_frame(events);
            return;
        }
        if let Some(comment) = line.strip_prefix(':') {
            let trimmed = comment.strip_prefix(' ').unwrap_or(comment);
            events.push(SseEvent::Comment(trimmed.to_string()));
            return;
        }

        let (field, raw_val) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };

        self.has_fields = true;
        match field {
            "event" => self.event_type = Some(raw_val.to_string()),
            "data" => self.data_lines.push(raw_val.to_string()),
            "id" if !raw_val.contains('\0') => self.last_id = Some(raw_val.to_string()),
            "retry" => {
                if let Ok(ms) = raw_val.parse::<u64>() {
                    self.retry = Some(ms);
                }
            }
            _ => {}
        }
    }

    fn dispatch_frame(&mut self, events: &mut Vec<SseEvent>) {
        if !self.has_fields && self.data_lines.is_empty() {
            return;
        }
        let data = self.data_lines.join("\n");
        let frame = SseFrame {
            event: self.event_type.take(),
            data,
            id: self.last_id.clone(),
            retry: self.retry.take(),
        };
        self.data_lines.clear();
        self.has_fields = false;
        events.push(SseEvent::Frame(frame));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_one_byte_chunks_and_multibyte_utf8_without_corruption() {
        let payload = concat!(
            ": keepalive\r\n",
            "event: content_block_delta\r\n",
            "data: {\"text\":\"你好世界🌍\"}\r\n",
            "data: {\"extra\":1}\r\n\r\n",
            "data: [DONE]\n\n",
        );

        let mut full = SseParser::new();
        let mut expected = full.feed(payload.as_bytes());
        expected.extend(full.finish());

        let mut byte_by_byte = SseParser::new();
        let mut actual = Vec::new();
        for b in payload.as_bytes() {
            actual.extend(byte_by_byte.feed(std::slice::from_ref(b)));
        }
        actual.extend(byte_by_byte.finish());

        assert_eq!(expected, actual);
        assert_eq!(actual.len(), 3);
        assert_eq!(actual[0], SseEvent::Comment("keepalive".to_string()));
        match &actual[1] {
            SseEvent::Frame(f) => {
                assert_eq!(f.event.as_deref(), Some("content_block_delta"));
                assert_eq!(f.data, "{\"text\":\"你好世界🌍\"}\n{\"extra\":1}");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
}
