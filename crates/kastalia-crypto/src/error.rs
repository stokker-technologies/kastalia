/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The one error every operation of the crate returns.

/* === Type Aliases === */

pub type Result<T, E = Error> = std::result::Result<T, E>;

/* === Enums === */

/// Why sealing, opening or verifying failed. Opening never says more than that the bytes do not
/// open, so an attacker learns nothing from the reason.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    /// The bytes were changed, truncated, reordered or sealed under another key.
    #[error("the data could not be decrypted: it is damaged or was sealed with another key")]
    Open,

    /// A signature does not match the bytes and the key.
    #[error("the signature does not match")]
    Signature,

    /// The bytes are not in a format this build understands.
    #[error("unsupported or malformed {0}")]
    Format(&'static str),

    /// The operating system's random source failed.
    #[error("the system random source failed")]
    Random,

    /// A key derivation was asked for impossible parameters.
    #[error("invalid key derivation parameters")]
    Parameters,
}
