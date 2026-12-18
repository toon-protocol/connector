//! The key a connector calls a claim store canister as (issue #1757).
//!
//! The claim store takes writes from a machine's key, a secp256k1 key written
//! as Nostr writes one: the 32 bytes of the BIP-340 point's x. Its caller on
//! the Internet Computer is the self-authenticating principal of that point
//! **with y even**, as a DER `SubjectPublicKeyInfo` with the point
//! uncompressed. A secret whose point has an odd y is negated first, so the
//! connector calls as the principal the store derives from the x alone.
//!
//! [`IcCallerKey`] holds the secret and exposes only what an IC agent needs:
//! the DER public key, and an ECDSA signature over SHA-256 of a message.

use k256::ecdsa::signature::Signer as _;
use k256::ecdsa::{Signature as EcdsaSignature, SigningKey};
use k256::elliptic_curve::sec1::ToEncodedPoint;

use crate::error::SignerError;

/// The DER of a secp256k1 `SubjectPublicKeyInfo` up to its uncompressed
/// point: the sequence, the algorithm (`id-ecPublicKey`, `secp256k1`) and the
/// bit string's head.
const SPKI_PREFIX: [u8; 23] = [
    0x30, 0x56, 0x30, 0x10, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x05, 0x2b,
    0x81, 0x04, 0x00, 0x0a, 0x03, 0x42, 0x00,
];

/// A machine key as an IC caller: the secret, normalised so its point's y is
/// even, and the DER public key the store derives the caller from.
pub struct IcCallerKey {
    signing: SigningKey,
    der: Vec<u8>,
}

impl std::fmt::Debug for IcCallerKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IcCallerKey")
            .field(
                "public_key",
                &self
                    .x_only()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>(),
            )
            .finish_non_exhaustive()
    }
}

impl IcCallerKey {
    /// The caller key of a 32-byte secp256k1 secret, negated if its point's
    /// y is odd.
    ///
    /// # Errors
    ///
    /// [`SignerError::InvalidKey`] for zero or a value not below the curve's
    /// order.
    pub fn from_secret_bytes(secret: [u8; 32]) -> Result<IcCallerKey, SignerError> {
        let key = k256::SecretKey::from_slice(&secret).map_err(|_| SignerError::InvalidKey)?;
        let odd = key.public_key().to_encoded_point(true).as_bytes()[0] == 0x03;
        let key = if odd {
            let negated = -*key.to_nonzero_scalar();
            k256::SecretKey::from(
                k256::NonZeroScalar::new(negated)
                    .into_option()
                    .ok_or(SignerError::InvalidKey)?,
            )
        } else {
            key
        };
        let mut der = SPKI_PREFIX.to_vec();
        der.extend_from_slice(key.public_key().to_encoded_point(false).as_bytes());
        Ok(IcCallerKey {
            signing: SigningKey::from(key),
            der,
        })
    }

    /// The DER `SubjectPublicKeyInfo` of the even-y point, uncompressed: what
    /// the caller's principal is derived from.
    pub fn public_key_der(&self) -> &[u8] {
        &self.der
    }

    /// The point's x: the key as Nostr writes it, and as the store names a
    /// machine's key.
    pub fn x_only(&self) -> [u8; 32] {
        let mut x = [0u8; 32];
        x.copy_from_slice(&self.der[SPKI_PREFIX.len() + 1..SPKI_PREFIX.len() + 33]);
        x
    }

    /// An ECDSA signature over SHA-256 of `message`, `r || s` with `s` low:
    /// the signature an IC request carries for a secp256k1 sender.
    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        let signature: EcdsaSignature = self.signing.sign(message);
        let signature = signature.normalize_s().unwrap_or(signature);
        signature.to_bytes().into()
    }
}

#[cfg(test)]
mod tests {
    use k256::ecdsa::signature::Verifier as _;
    use k256::ecdsa::VerifyingKey;

    use super::*;

    /// A secret whose point's y is even, and one whose is odd: found, not
    /// assumed, so both branches are always run.
    fn secrets() -> ([u8; 32], [u8; 32]) {
        let mut even = None;
        let mut odd = None;
        for byte in 1u8..=255 {
            let secret = [byte; 32];
            let key = k256::SecretKey::from_slice(&secret).expect("a scalar");
            match key.public_key().to_encoded_point(true).as_bytes()[0] {
                0x02 => even = even.or(Some(secret)),
                _ => odd = odd.or(Some(secret)),
            }
            if let (Some(even), Some(odd)) = (even, odd) {
                return (even, odd);
            }
        }
        unreachable!("both parities occur among 255 keys")
    }

    /// The caller is named by the BIP-340 public key, whatever the secret's
    /// parity: the x a Schnorr key of the same secret publishes.
    #[test]
    fn the_caller_key_is_the_bip340_public_key_of_its_secret() {
        let (even, odd) = secrets();
        for secret in [even, odd] {
            let schnorr = k256::schnorr::SigningKey::from_bytes(&secret).expect("a key");
            let x: [u8; 32] = schnorr.verifying_key().to_bytes().into();
            let caller = IcCallerKey::from_secret_bytes(secret).expect("a key");
            assert_eq!(caller.x_only(), x);
            let der = caller.public_key_der();
            assert_eq!(der.len(), 88, "SPKI with a 65-byte uncompressed point");
            assert_eq!(der[23], 0x04, "uncompressed");
            assert_eq!(der[87] % 2, 0, "y is even");
        }
    }

    /// A signature verifies under the DER public key, with `s` low.
    #[test]
    fn a_signature_verifies_under_the_callers_public_key() {
        let (_, odd) = secrets();
        let caller = IcCallerKey::from_secret_bytes(odd).expect("a key");
        let verifying =
            VerifyingKey::from_sec1_bytes(&caller.public_key_der()[23..]).expect("a point");
        let signature = caller.sign(b"a request id");
        let parsed = EcdsaSignature::from_slice(&signature).expect("r || s");
        assert!(parsed.normalize_s().is_none(), "s is low");
        verifying
            .verify(b"a request id", &parsed)
            .expect("verifies");
    }

    #[test]
    fn zero_is_no_key() {
        assert_eq!(
            IcCallerKey::from_secret_bytes([0; 32]).unwrap_err(),
            SignerError::InvalidKey
        );
    }
}
