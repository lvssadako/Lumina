//! Random numbers from the operating system, for the secrets of a sign-in.

use thiserror::Error;

/// The operating system could not give random numbers.
#[derive(Debug, Error)]
#[error("the operating system could not provide random numbers: {0}")]
pub struct RandomError(String);

/// `N` bytes from the operating system's secure random source. A sign-in
/// refuses to start without them rather than fall back to something guessable.
///
/// # Errors
///
/// [`RandomError`] if the system has no random source to give.
pub fn random_bytes<const N: usize>() -> Result<[u8; N], RandomError> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|error| RandomError(error.to_string()))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_the_size_asked_for_and_differ_each_time() {
        let a = random_bytes::<48>().unwrap();
        let b = random_bytes::<48>().unwrap();
        assert_ne!(a, b);
        assert_ne!(a, [0; 48], "all zeros has a chance of 2^-384");
        assert_eq!(random_bytes::<0>().unwrap().len(), 0);
    }
}
