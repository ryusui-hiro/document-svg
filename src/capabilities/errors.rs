//! The error codes: the stable code of each kind of error, the same in every
//! runtime, and how a caller with only a message finds it.

use super::ErrorCode;

/// Error codes, in the order of `tests/fixtures/sdk-capabilities/contract.json`.
pub const ERROR_CODES: [(&str, Option<&str>, &str); 14] = [
    (
        "invalid_input",
        Some("invalid input: "),
        "The input is malformed or empty, or an option has a value the core refuses.",
    ),
    (
        "unsupported_input",
        Some("unsupported input: "),
        "The format, or a feature inside it, is not read by this operation.",
    ),
    (
        "limit_exceeded",
        Some("safety limit exceeded: "),
        "A size, page, event or text-layer limit stopped the work; raise the limit or split the input.",
    ),
    (
        "io",
        Some("I/O error: "),
        "Reading or writing a file failed.",
    ),
    (
        "pdf",
        Some("PDF error: "),
        "The PDF structure could not be read.",
    ),
    (
        "xml",
        Some("XML error: "),
        "XML in the input could not be parsed.",
    ),
    (
        "zip",
        Some("ZIP error: "),
        "A ZIP package could not be read.",
    ),
    (
        "json",
        Some("JSON error: "),
        "JSON could not be read or written.",
    ),
    (
        "invalid_argument",
        None,
        "A binding refused an argument before calling the core (a wrong type or a negative limit).",
    ),
    (
        "unsupported_operation",
        None,
        "The runtime does not offer the operation; capabilities() says why and where it is offered.",
    ),
    (
        "callback_failed",
        None,
        "A page callback supplied by the caller threw; conversion stopped after the pages already delivered.",
    ),
    (
        "cancelled",
        None,
        "The host closed or replaced the document before conversion finished.",
    ),
    (
        "version_mismatch",
        None,
        "The JavaScript glue, the WebAssembly module and the core report different versions.",
    ),
    (
        "internal",
        None,
        "Anything else, such as a failed worker; the message has the detail.",
    ),
];

pub(super) fn error_codes() -> Vec<ErrorCode> {
    ERROR_CODES
        .iter()
        .map(|(code, message_prefix, description)| ErrorCode {
            code,
            message_prefix: *message_prefix,
            description,
        })
        .collect()
}

/// The error code of an error message, by the prefix the core writes, for a
/// caller that only has the message.
pub fn error_code_of_message(message: &str) -> &'static str {
    ERROR_CODES
        .iter()
        .find(|(_, prefix, _)| prefix.is_some_and(|prefix| message.starts_with(prefix)))
        .map_or("internal", |(code, _, _)| code)
}

impl crate::Error {
    /// The stable code of this error, the same in every runtime; see
    /// [`ERROR_CODES`].
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "invalid_input",
            Self::Unsupported(_) => "unsupported_input",
            Self::LimitExceeded(_) => "limit_exceeded",
            Self::Io(_) => "io",
            Self::Pdf(_) => "pdf",
            Self::Xml(_) => "xml",
            Self::Zip(_) => "zip",
            Self::Json(_) => "json",
        }
    }
}
