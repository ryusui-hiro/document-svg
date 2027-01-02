//! Reads the web archives (MHT) that programs store in Word documents.

use base64::Engine;

/// Parts in parts, past which the inner ones are not read.
const MAX_DEPTH: usize = 8;
const MAX_PARTS: usize = 10_000;

/// One file of an archive.
#[derive(Debug, Default)]
pub(super) struct Part {
    /// `text/html` and the like, in lower case.
    pub(super) kind: String,
    pub(super) charset: Option<String>,
    location: Option<String>,
    id: Option<String>,
    pub(super) bytes: Vec<u8>,
}

/// The files of an archive.
#[derive(Debug, Default)]
pub(super) struct Archive(Vec<Part>);

impl Archive {
    pub(super) fn parse(bytes: &[u8]) -> Self {
        let mut own = Self::default();
        own.read(bytes, 0);
        own
    }

    fn read(&mut self, bytes: &[u8], depth: usize) {
        let (head, body) = split_head(bytes);
        let headers = headers(head);
        let header = |name: &str| {
            headers
                .iter()
                .find(|(own, _)| own == name)
                .map(|(_, value)| value.as_str())
        };
        let content = header("content-type").unwrap_or("text/html");
        let kind = content
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if kind.starts_with("multipart/") {
            if let Some(boundary) = parameter(content, "boundary")
                && depth < MAX_DEPTH
            {
                for part in split_parts(body, &boundary) {
                    self.read(part, depth + 1);
                }
            }
            return;
        }
        if self.0.len() >= MAX_PARTS {
            return;
        }
        let coding = header("content-transfer-encoding")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        self.0.push(Part {
            charset: parameter(content, "charset"),
            kind,
            location: header("content-location").map(|value| value.trim().to_owned()),
            id: header("content-id").map(|value| value.trim().trim_matches(['<', '>']).to_owned()),
            bytes: match coding.as_str() {
                "base64" => {
                    let data: Vec<u8> = body
                        .iter()
                        .copied()
                        .filter(|byte| !byte.is_ascii_whitespace())
                        .collect();
                    base64::engine::general_purpose::STANDARD
                        .decode(data)
                        .unwrap_or_default()
                }
                "quoted-printable" => unquoted(body),
                _ => body.to_vec(),
            },
        });
    }

    pub(super) fn page(&self) -> Option<&Part> {
        self.0
            .iter()
            .find(|part| matches!(part.kind.as_str(), "text/html" | "application/xhtml+xml"))
    }

    /// The file that an address in the page leads to.
    pub(super) fn find(&self, address: &str) -> Option<&Part> {
        if let Some(id) = address.strip_prefix("cid:") {
            return self.0.iter().find(|part| part.id.as_deref() == Some(id));
        }
        let relative = format!("/{}", address.trim_start_matches("./"));
        let exact = |part: &&Part| part.location.as_deref() == Some(address);
        let below = |part: &&Part| {
            part.location
                .as_deref()
                .is_some_and(|location| location.ends_with(&relative))
        };
        self.0
            .iter()
            .find(exact)
            .or_else(|| self.0.iter().find(below).filter(|_| !address.is_empty()))
    }
}

/// The headers and what follows the empty line after them.
fn split_head(bytes: &[u8]) -> (&[u8], &[u8]) {
    let mut from = 0;
    while from < bytes.len() {
        let end = bytes[from..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |at| from + at + 1);
        if bytes[from..end].iter().all(u8::is_ascii_whitespace) {
            // Empty lines may stand before the first header.
            if bytes[..from].iter().all(u8::is_ascii_whitespace) {
                from = end;
                continue;
            }
            return (&bytes[..from], &bytes[end..]);
        }
        from = end;
    }
    (bytes, &[])
}

/// Headers by their names in lower case, each on one line.
fn headers(head: &[u8]) -> Vec<(String, String)> {
    let text = String::from_utf8_lossy(head);
    let mut found: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            if let Some((_, value)) = found.last_mut() {
                value.push(' ');
                value.push_str(line.trim());
            }
        } else if let Some((name, value)) = line.split_once(':') {
            found.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    found
}

fn parameter(header: &str, name: &str) -> Option<String> {
    header.split(';').skip(1).find_map(|part| {
        let (own, value) = part.split_once('=')?;
        own.trim()
            .eq_ignore_ascii_case(name)
            .then(|| value.trim().trim_matches('"').to_owned())
    })
}

/// What stands between the lines that are the boundary.
fn split_parts<'a>(body: &'a [u8], boundary: &str) -> Vec<&'a [u8]> {
    let mark = format!("--{boundary}");
    let mut parts = Vec::new();
    let mut start = None;
    let mut from = 0;
    while from < body.len() {
        let end = body[from..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(body.len(), |at| from + at + 1);
        if let Some(rest) = body[from..end].strip_prefix(mark.as_bytes()) {
            let rest = rest.trim_ascii();
            if rest.is_empty() || rest == b"--" {
                if let Some(start) = start.replace(end) {
                    parts.push(&body[start..from]);
                }
                if rest == b"--" {
                    return parts;
                }
            }
        }
        from = end;
    }
    if let Some(start) = start {
        parts.push(&body[start..]);
    }
    parts
}

fn unquoted(body: &[u8]) -> Vec<u8> {
    let mut own = Vec::with_capacity(body.len());
    let mut at = 0;
    while at < body.len() {
        if body[at] != b'=' {
            own.push(body[at]);
            at += 1;
            continue;
        }
        let digit = |at: usize| {
            body.get(at)
                .and_then(|byte| char::from(*byte).to_digit(16))
                .map(|digit| digit as u8)
        };
        if let (Some(high), Some(low)) = (digit(at + 1), digit(at + 2)) {
            own.push(high * 16 + low);
            at += 3;
        } else {
            // A line that goes on.
            at += 1;
            let blank = body[at..]
                .iter()
                .take_while(|byte| matches!(byte, b' ' | b'\t' | b'\r'))
                .count();
            if body.get(at + blank) == Some(&b'\n') {
                at += blank + 1;
            } else {
                own.push(b'=');
            }
        }
    }
    own
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_page_and_its_pictures() {
        let archive = Archive::parse(
            b"MIME-Version: 1.0\r\nContent-Type: multipart/related;\r\n boundary=\"=_x\"\r\n\r\n\
              --=_x\r\nContent-Type: text/html; charset=\"utf-8\"\r\n\
              Content-Transfer-Encoding: quoted-printable\r\n\
              Content-Location: file:///C:/a/page.htm\r\n\r\n<p class=3D\"a\">caf=C3=A9 =\r\nau lait</p>\r\n\
              --=_x\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: base64\r\n\
              Content-ID: <one>\r\nContent-Location: file:///C:/a/img/1.png\r\n\r\nQUJD\r\n--=_x--\r\n",
        );
        let page = archive.page().unwrap();
        assert_eq!(page.charset.as_deref(), Some("utf-8"));
        assert_eq!(
            String::from_utf8_lossy(&page.bytes).trim(),
            "<p class=\"a\">café au lait</p>"
        );
        for address in [
            "cid:one",
            "img/1.png",
            "./img/1.png",
            "file:///C:/a/img/1.png",
        ] {
            assert_eq!(archive.find(address).unwrap().bytes, b"ABC", "{address}");
        }
        assert!(archive.find("2.png").is_none());
        assert!(archive.find("").is_none());
    }
}
