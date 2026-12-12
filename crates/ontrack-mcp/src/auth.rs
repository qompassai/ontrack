//! Bearer-token authentication for the loopback HTTP transport.
//!
//! The token is the only credential on the on-device / QA surface. It is
//! always operator-supplied (env `ONTRACK_MCP_TOKEN` on desktop, the JNI
//! bridge argument on Android); there is no default and no fallback.

use anyhow::{anyhow, Result};

/// Minimum accepted token length. Anything shorter is refused at startup
/// rather than silently weakening the only gate on the surface.
pub const MIN_TOKEN_LEN: usize = 16;

/// Validate an operator-supplied token at server-start time.
///
/// # Errors
/// Returns an error for empty or too-short tokens.
pub fn validate_token(token: &str) -> Result<()> {
    if token.len() < MIN_TOKEN_LEN {
        return Err(anyhow!(
            "MCP token too short: {} bytes, minimum is {MIN_TOKEN_LEN}",
            token.len()
        ));
    }
    Ok(())
}

/// Constant-time token comparison.
///
/// The fold runs over the longer input and mixes the length difference
/// into the accumulator, so neither content nor length short-circuits.
#[must_use]
pub fn token_matches(presented: &str, expected: &str) -> bool {
    let a = presented.as_bytes();
    let b = expected.as_bytes();
    let mut diff: u32 = (a.len() ^ b.len()) as u32;
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= u32::from(x ^ y);
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_token_accepted() {
        assert!(token_matches("0123456789abcdef", "0123456789abcdef"));
    }

    #[test]
    fn different_token_refused() {
        assert!(!token_matches("0123456789abcdeX", "0123456789abcdef"));
    }

    #[test]
    fn different_length_refused() {
        assert!(!token_matches("0123456789abcdef00", "0123456789abcdef"));
        assert!(!token_matches("0123", "0123456789abcdef"));
        assert!(!token_matches("", "0123456789abcdef"));
    }

    #[test]
    fn short_token_rejected_at_startup() {
        assert!(validate_token("short").is_err());
        assert!(validate_token("").is_err());
        assert!(validate_token("0123456789abcdef").is_ok());
    }
}
