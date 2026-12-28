//! The password that opens an encrypted file, from its owner's.
//!
//! Up to revision 4 of the standard security handler, the file is encrypted
//! with a key made from the user password, and `/O` holds that password
//! encrypted with the owner's (ISO 32000-1, 7.6.3.4). lopdf knows whether a
//! password is the owner's, but then makes the key from it.

use lopdf::{Document, EncryptionState, EncryptionVersion, Permissions};

/// What fills a password up to 32 bytes (ISO 32000-1, algorithm 2).
const PADDING: [u8; 32] = [
    0x28, 0xBF, 0x4E, 0x5E, 0x4E, 0x75, 0x8A, 0x41, 0x64, 0x00, 0x4E, 0x56, 0xFF, 0xFA, 0x01, 0x08,
    0x2E, 0x2E, 0x00, 0xB6, 0xD0, 0x68, 0x3E, 0x80, 0x2F, 0x0C, 0xA9, 0xFE, 0x64, 0x53, 0x69, 0x7A,
];

/// The user password of a document that `password` opens as its owner, or
/// `None` where it does not or where the key does not depend on it.
/// `document` has its `/Encrypt` and `/ID` in the trailer.
pub(super) fn user_password_from_owners(document: &Document, password: &str) -> Option<String> {
    if password.is_empty()
        || document.authenticate_user_password(password).is_ok()
        || document.authenticate_owner_password(password).is_err()
    {
        return None;
    }
    let dictionary = document.get_encrypted().ok()?;
    let revision = dictionary.get(b"R").and_then(|value| value.as_i64()).ok()?;
    let stored = dictionary.get(b"O").and_then(|value| value.as_str()).ok()?;
    let key_length = dictionary
        .get(b"Length")
        .and_then(|value| value.as_i64())
        .ok()
        .and_then(|length| usize::try_from(length).ok())
        .unwrap_or(if revision == 4 { 128 } else { 40 });
    // The encryption adds a stream of bytes that only the owner password
    // decides, so a known user password shows what that stream is.
    let version = match revision {
        2 => EncryptionVersion::V1 {
            document,
            owner_password: password,
            user_password: "",
            permissions: Permissions::all(),
        },
        3 | 4 => EncryptionVersion::V2 {
            document,
            owner_password: password,
            user_password: "",
            key_length,
            permissions: Permissions::all(),
        },
        _ => return None,
    };
    let known = EncryptionState::try_from(version).ok()?;
    let padded = stored
        .iter()
        .zip(known.owner_value())
        .zip(PADDING)
        .map(|((stored, known), padding)| stored ^ known ^ padding)
        .collect::<Vec<_>>();
    if padded.len() != PADDING.len() {
        return None;
    }
    let length = (0..=padded.len()).find(|length| PADDING.starts_with(&padded[*length..]))?;
    let user = padded[..length]
        .iter()
        .map(|byte| char::from(*byte))
        .collect::<String>();
    document.authenticate_user_password(&user).ok()?;
    Some(user)
}
