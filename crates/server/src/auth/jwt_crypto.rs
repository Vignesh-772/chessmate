//! The signature arithmetic under `jsonwebtoken`, for the three algorithms
//! this server signs or checks: HS256 (our sessions, LiveKit grants), RS256
//! (Google and Apple id tokens, Google service-account assertions) and ES256
//! (Apple client secrets).
//!
//! jsonwebtoken's bundled RustCrypto backend (`rust_crypto`) still links
//! p256 and p384 0.13, and through them crypto-bigint 0.5 (RUSTSEC-2026-0387).
//! Its other backend, `aws_lc_rs`, is C. So the crate is built with neither,
//! and this module installs a `CryptoProvider` of its own: that backend's code
//! for these three algorithms, on the same `hmac`, `sha2` and `rsa` releases,
//! with ECDSA one release on (p256 0.14). jsonwebtoken still does everything
//! else: it parses the token, refuses an algorithm its `Validation` does not
//! name, and checks issuer, audience, expiry and the rest.
//!
//! A process has one provider, and jsonwebtoken settles on one at its first
//! signature. Its fallback, with no backend compiled in, panics on use, so every
//! sign and verify goes through [`encode`] and [`decode`] here, which install
//! this one first. Calling `jsonwebtoken::encode` or `decode` directly is
//! refused by clippy (`clippy.toml`'s `disallowed-methods`) for that reason.
//!
//! Any other algorithm is refused as `UnsupportedAlgorithm`. Nothing here asks
//! for another, and a token only reaches a verifier through a `Validation` that
//! names its algorithm.

use hmac::{Hmac, Mac};
use jsonwebtoken::crypto::{CryptoProvider, JwtSigner, JwtVerifier, KeyUtils};
use jsonwebtoken::errors::{Error, ErrorKind, Result};
use jsonwebtoken::jwk::{EllipticCurve, ThumbprintHash};
use jsonwebtoken::signature::{self, RandomizedSigner as _, SignatureEncoding as _};
use jsonwebtoken::{
    Algorithm, AlgorithmFamily, DecodingKey, DecodingKeyKind, EncodingKey, Header, TokenData,
    Validation,
};
use p256::ecdsa as es256;
use p256::pkcs8::DecodePrivateKey as _;
use rsa::pkcs1::{DecodeRsaPrivateKey as _, DecodeRsaPublicKey as _};
use rsa::{BigUint, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sha2::{Digest as _, Sha256};

/// Makes this module's provider the process's. Idempotent; [`encode`] and
/// [`decode`] call it, so nothing else needs to.
pub fn install() {
    // Err means a provider is already in place: ours, from an earlier call.
    // The only other way is a jsonwebtoken call that bypassed this module,
    // which settles on jsonwebtoken's panicking fallback; clippy refuses those.
    let _ = CryptoProvider::install_default(&PROVIDER);
}

/// [`jsonwebtoken::encode`], with this module's provider installed.
///
/// # Errors
/// As `jsonwebtoken::encode`.
#[allow(clippy::disallowed_methods)]
pub fn encode<T: Serialize>(header: &Header, claims: &T, key: &EncodingKey) -> Result<String> {
    install();
    jsonwebtoken::encode(header, claims, key)
}

/// [`jsonwebtoken::decode`], with this module's provider installed.
///
/// # Errors
/// As `jsonwebtoken::decode`.
#[allow(clippy::disallowed_methods)]
pub fn decode<T: DeserializeOwned>(
    token: impl AsRef<[u8]>,
    key: &DecodingKey,
    validation: &Validation,
) -> Result<TokenData<T>> {
    install();
    jsonwebtoken::decode(token, key, validation)
}

static PROVIDER: CryptoProvider = CryptoProvider {
    signer_factory: signer,
    verifier_factory: verifier,
    // Only `Jwk::from_encoding_key`, `from_decoding_key` and `thumbprint` use
    // these, and this server builds no JWKs: it reads the issuers' own.
    key_utils: KeyUtils {
        rsa_pub_components_from_private_key: no_jwk_components,
        rsa_pub_components_from_public_key: no_jwk_components,
        ec_pub_components_from_private_key: no_jwk_ec_components,
        ed_pub_components_from_private_key: no_jwk_ed_components,
        compute_digest: no_jwk_digest,
    },
};

fn signer(algorithm: &Algorithm, key: &EncodingKey) -> Result<Box<dyn JwtSigner>> {
    Ok(match algorithm {
        Algorithm::HS256 => Box::new(Hs256::new(key.family(), Ok(key.as_bytes()))?),
        Algorithm::RS256 => Box::new(Rs256Signer::new(key)?),
        Algorithm::ES256 => Box::new(Es256Signer::new(key)?),
        _ => return Err(ErrorKind::UnsupportedAlgorithm.into()),
    })
}

fn verifier(algorithm: &Algorithm, key: &DecodingKey) -> Result<Box<dyn JwtVerifier>> {
    Ok(match algorithm {
        Algorithm::HS256 => Box::new(Hs256::new(key.family(), key.try_get_as_bytes())?),
        Algorithm::RS256 => Box::new(Rs256Verifier::new(key)?),
        Algorithm::ES256 => Box::new(Es256Verifier::new(key)?),
        _ => return Err(ErrorKind::UnsupportedAlgorithm.into()),
    })
}

/// A key of `family` may serve only its own algorithms. jsonwebtoken checks
/// this before signing too; the backend checked it again, and so do we.
fn require(family: AlgorithmFamily, wanted: AlgorithmFamily) -> Result<()> {
    if family == wanted {
        Ok(())
    } else {
        Err(ErrorKind::InvalidKeyFormat.into())
    }
}

/// HMAC-SHA256, keyed once; each signature starts from a clone of the key.
struct Hs256(Hmac<Sha256>);

impl Hs256 {
    fn new(family: AlgorithmFamily, secret: Result<&[u8]>) -> Result<Self> {
        require(family, AlgorithmFamily::Hmac)?;
        Hmac::new_from_slice(secret?)
            .map(Self)
            .map_err(|_| ErrorKind::InvalidKeyFormat.into())
    }
}

impl signature::Signer<Vec<u8>> for Hs256 {
    fn try_sign(&self, msg: &[u8]) -> std::result::Result<Vec<u8>, signature::Error> {
        let mut mac = self.0.clone();
        mac.update(msg);
        Ok(mac.finalize().into_bytes().to_vec())
    }
}

impl signature::Verifier<Vec<u8>> for Hs256 {
    fn verify(&self, msg: &[u8], signature: &Vec<u8>) -> std::result::Result<(), signature::Error> {
        let mut mac = self.0.clone();
        mac.update(msg);
        // Constant-time: a byte-by-byte compare would leak the tag.
        mac.verify_slice(signature)
            .map_err(|_| signature::Error::new())
    }
}

impl JwtSigner for Hs256 {
    fn algorithm(&self) -> Algorithm {
        Algorithm::HS256
    }
}

impl JwtVerifier for Hs256 {
    fn algorithm(&self) -> Algorithm {
        Algorithm::HS256
    }
}

/// RSASSA-PKCS1-v1_5 with SHA-256. The key is read at signing time, as the
/// backend did, so a bad key fails the signature rather than the setup.
struct Rs256Signer(EncodingKey);

impl Rs256Signer {
    fn new(key: &EncodingKey) -> Result<Self> {
        require(key.family(), AlgorithmFamily::Rsa)?;
        Ok(Self(key.clone()))
    }
}

impl signature::Signer<Vec<u8>> for Rs256Signer {
    fn try_sign(&self, msg: &[u8]) -> std::result::Result<Vec<u8>, signature::Error> {
        let key = RsaPrivateKey::from_pkcs1_der(self.0.as_bytes())
            .map_err(signature::Error::from_source)?;
        // The randomness only blinds the private-key operation (see deny.toml
        // on RUSTSEC-2023-0071); PKCS#1 v1.5 signatures are deterministic.
        let signed = rsa::pkcs1v15::SigningKey::<Sha256>::new(key)
            .try_sign_with_rng(&mut rsa::rand_core::OsRng, msg)?;
        Ok(signed.to_vec())
    }
}

impl JwtSigner for Rs256Signer {
    fn algorithm(&self) -> Algorithm {
        Algorithm::RS256
    }
}

/// As [`Rs256Signer`]: the key is read at verification time, so a malformed
/// one reads as a bad signature, as it did under the backend.
struct Rs256Verifier(DecodingKey);

impl Rs256Verifier {
    fn new(key: &DecodingKey) -> Result<Self> {
        require(key.family(), AlgorithmFamily::Rsa)?;
        Ok(Self(key.clone()))
    }
}

impl signature::Verifier<Vec<u8>> for Rs256Verifier {
    fn verify(&self, msg: &[u8], signature: &Vec<u8>) -> std::result::Result<(), signature::Error> {
        let key = match self.0.kind() {
            DecodingKeyKind::SecretOrDer(der) => {
                RsaPublicKey::from_pkcs1_der(der).map_err(signature::Error::from_source)?
            }
            DecodingKeyKind::RsaModulusExponent { n, e } => {
                RsaPublicKey::new(BigUint::from_bytes_be(n), BigUint::from_bytes_be(e))?
            }
        };
        key.verify(
            Pkcs1v15Sign::new::<Sha256>(),
            &Sha256::digest(msg),
            signature,
        )
        .map_err(signature::Error::from_source)
    }
}

impl JwtVerifier for Rs256Verifier {
    fn algorithm(&self) -> Algorithm {
        Algorithm::RS256
    }
}

/// ECDSA on P-256 with SHA-256 and RFC 6979 nonces; the signature is JWS's
/// fixed 64 bytes, r then s (RFC 7518 §3.4), never DER.
struct Es256Signer(es256::SigningKey);

impl Es256Signer {
    fn new(key: &EncodingKey) -> Result<Self> {
        require(key.family(), AlgorithmFamily::Ec)?;
        es256::SigningKey::from_pkcs8_der(key.as_bytes())
            .map(Self)
            .map_err(|_| ErrorKind::InvalidEcdsaKey.into())
    }
}

impl signature::Signer<Vec<u8>> for Es256Signer {
    fn try_sign(&self, msg: &[u8]) -> std::result::Result<Vec<u8>, signature::Error> {
        let signed: es256::Signature = p256::ecdsa::signature::Signer::try_sign(&self.0, msg)
            .map_err(|_| signature::Error::new())?;
        Ok(signed.to_vec())
    }
}

impl JwtSigner for Es256Signer {
    fn algorithm(&self) -> Algorithm {
        Algorithm::ES256
    }
}

struct Es256Verifier(es256::VerifyingKey);

impl Es256Verifier {
    fn new(key: &DecodingKey) -> Result<Self> {
        require(key.family(), AlgorithmFamily::Ec)?;
        es256::VerifyingKey::from_sec1_bytes(key.try_get_as_bytes()?)
            .map(Self)
            .map_err(|_| ErrorKind::InvalidEcdsaKey.into())
    }
}

impl signature::Verifier<Vec<u8>> for Es256Verifier {
    fn verify(&self, msg: &[u8], signature: &Vec<u8>) -> std::result::Result<(), signature::Error> {
        // Exactly 64 bytes, with r and s each in [1, n): a DER signature, or
        // one padded or cut short, is refused here.
        let signature =
            es256::Signature::from_slice(signature).map_err(|_| signature::Error::new())?;
        p256::ecdsa::signature::Verifier::verify(&self.0, msg, &signature)
            .map_err(|_| signature::Error::new())
    }
}

impl JwtVerifier for Es256Verifier {
    fn algorithm(&self) -> Algorithm {
        Algorithm::ES256
    }
}

fn no_jwk_components(_: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
    Err(Error::from(ErrorKind::UnsupportedAlgorithm))
}

fn no_jwk_ec_components(_: &[u8], _: Algorithm) -> Result<(EllipticCurve, Vec<u8>, Vec<u8>)> {
    Err(Error::from(ErrorKind::UnsupportedAlgorithm))
}

fn no_jwk_ed_components(_: &[u8], _: &EllipticCurve) -> Result<Vec<u8>> {
    Err(Error::from(ErrorKind::UnsupportedAlgorithm))
}

fn no_jwk_digest(_: &[u8], _: ThumbprintHash) -> Result<Vec<u8>> {
    Err(Error::from(ErrorKind::UnsupportedAlgorithm))
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use super::*;

    /// RFC 7515's examples sign this JWS payload; the header differs by
    /// algorithm.
    const RFC_PAYLOAD: &str = "eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFtcGxlLmNvbS9pc19yb290Ijp0cnVlfQ";

    fn b64(text: &str) -> Vec<u8> {
        URL_SAFE_NO_PAD
            .decode(text)
            .expect("test vectors are base64url")
    }

    fn verifies(algorithm: Algorithm, key: &DecodingKey, input: &str, signature: &[u8]) -> bool {
        verifier(&algorithm, key)
            .expect("the provider builds a verifier for this key")
            .verify(input.as_bytes(), &signature.to_vec())
            .is_ok()
    }

    /// Flips one bit of `bytes`.
    fn flipped(bytes: &[u8], at: usize) -> Vec<u8> {
        let mut out = bytes.to_vec();
        out[at] ^= 1;
        out
    }

    #[test]
    fn hs256_reproduces_and_verifies_rfc_7515_appendix_a1() {
        let secret = b64(
            "AyM1SysPpbyDfgZld3umj1qzKObwVMkoqQ-EstJQLr_T-1qS0gZH75aKtMN3Yj0iPS4hcgUuTwjAzZr1Z9CAow",
        );
        let input = format!("eyJ0eXAiOiJKV1QiLA0KICJhbGciOiJIUzI1NiJ9.{RFC_PAYLOAD}");
        let expected = b64("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");

        let signed = signer(&Algorithm::HS256, &EncodingKey::from_secret(&secret))
            .unwrap()
            .try_sign(input.as_bytes())
            .unwrap();
        assert_eq!(
            signed, expected,
            "HS256 is deterministic: RFC 7515's own tag"
        );

        let key = DecodingKey::from_secret(&secret);
        assert!(verifies(Algorithm::HS256, &key, &input, &expected));
        assert!(
            !verifies(Algorithm::HS256, &key, &input, &flipped(&expected, 0)),
            "a changed tag must not verify"
        );
        assert!(
            !verifies(Algorithm::HS256, &key, &input, &expected[..31]),
            "a truncated tag must not verify"
        );
    }

    #[test]
    fn rs256_signs_as_openssl_does_and_verifies_from_jwk_components() {
        // RFC 7515 A.2's signing input, signed with the fixture key by
        // `openssl dgst -sha256 -sign tests/fixtures/test_signing_key.pem`:
        // PKCS#1 v1.5 is deterministic, so any correct signer agrees.
        let input = format!("eyJhbGciOiJSUzI1NiJ9.{RFC_PAYLOAD}");
        let expected = b64(
            "dRpZehN2l1x002dYQzZ4ug4zG4Ay0FEuhosRDSESZSZ-B_83B1XQ0qK2Ii6FRYEFnoQbtXHs1wIioCTHgIJf9Hlj2ip81wEYUs8afeiDRp5UaW5Upw394RoCQbqEUVK_ndy__AtxAOCbNZwSHdGopFRkMf-SbLWQQY2Bua-Q6_orU_hjWWDLV8tJBFUjsgR52uU046SSkaLSNP8o3Wb0YLAoDaKn-JgsuFLX7yATYiFXMxURvoIIYakYh59qTusUQ-8P869TyBmQdS2twiA951-GN2AxeYJ7FJCVyDL80MZQJWDkiMO5q-sjjX9NRvY3U_C4sqU9VvJF8NBVyP_ufw",
        );
        let private =
            EncodingKey::from_rsa_pem(include_bytes!("../../tests/fixtures/test_signing_key.pem"))
                .unwrap();
        let signed = signer(&Algorithm::RS256, &private)
            .unwrap()
            .try_sign(input.as_bytes())
            .unwrap();
        assert_eq!(signed, expected, "RS256 must be PKCS#1 v1.5 over SHA-256");

        let jwks: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/test_jwks.json")).unwrap();
        let jwk = &jwks["keys"][0];
        let public = DecodingKey::from_rsa_components(
            jwk["n"].as_str().unwrap(),
            jwk["e"].as_str().unwrap(),
        )
        .unwrap();
        assert!(verifies(Algorithm::RS256, &public, &input, &expected));
        assert!(
            !verifies(Algorithm::RS256, &public, &input, &flipped(&expected, 100)),
            "a changed signature must not verify"
        );
        assert!(
            !verifies(Algorithm::RS256, &public, &format!("{input}x"), &expected),
            "a changed message must not verify"
        );
    }

    #[test]
    fn es256_verifies_rfc_7515_appendix_a3_and_only_in_jws_form() {
        let key = DecodingKey::from_ec_components(
            "f83OJ3D2xF1Bg8vub9tLe1gHMzV76e8Tus9uPHvRVEU",
            "x_FEzRu9m36HLN_tue659LNpXW6pCyStikYjKIWI5a0",
        )
        .unwrap();
        let input = format!("eyJhbGciOiJFUzI1NiJ9.{RFC_PAYLOAD}");
        let signature = b64(
            "DtEhU3ljbEg8L38VWAfUAqOyKAM6-Xx-F4GawxaepmXFCgfTjDxw5djxLa8ISlSApmWQxfKTUJqPP3-Kg6NU1Q",
        );
        assert!(
            verifies(Algorithm::ES256, &key, &input, &signature),
            "RFC 7515's ES256 example must verify"
        );
        assert!(!verifies(
            Algorithm::ES256,
            &key,
            &input,
            &flipped(&signature, 40)
        ));

        // The same r and s as DER: JWS never carries that form (RFC 7518 §3.4).
        let der = es256::Signature::from_slice(&signature).unwrap().to_der();
        assert!(
            !verifies(Algorithm::ES256, &key, &input, der.as_bytes()),
            "an ES256 JWS signature is r||s, never DER"
        );
        let mut padded = signature.clone();
        padded.push(0);
        assert!(!verifies(Algorithm::ES256, &key, &input, &padded));
    }

    #[test]
    fn es256_signatures_verify_against_the_signing_keys_public_half() {
        let private =
            EncodingKey::from_ec_pem(include_bytes!("../../tests/fixtures/test_apple_key.p8"))
                .unwrap();
        let public = DecodingKey::from_ec_pem(include_bytes!(
            "../../tests/fixtures/test_apple_key.pub.pem"
        ))
        .unwrap();
        let input = format!("eyJhbGciOiJFUzI1NiJ9.{RFC_PAYLOAD}");
        let signed = signer(&Algorithm::ES256, &private)
            .unwrap()
            .try_sign(input.as_bytes())
            .unwrap();
        assert_eq!(signed.len(), 64, "JWS ES256 signatures are r||s, 64 bytes");
        assert!(verifies(Algorithm::ES256, &public, &input, &signed));
    }

    #[test]
    fn a_key_serves_only_its_own_family() {
        let hmac = DecodingKey::from_secret(b"secret");
        let rsa = DecodingKey::from_rsa_components("AQAB", "AQAB").unwrap();
        for (algorithm, key) in [
            (Algorithm::RS256, &hmac),
            (Algorithm::ES256, &hmac),
            (Algorithm::HS256, &rsa),
            (Algorithm::ES256, &rsa),
        ] {
            assert!(
                matches!(
                    verifier(&algorithm, key)
                        .map(|_| ())
                        .map_err(|e| e.into_kind()),
                    Err(ErrorKind::InvalidKeyFormat)
                ),
                "{algorithm:?} must refuse a key of another family"
            );
        }
        assert!(
            signer(&Algorithm::RS256, &EncodingKey::from_secret(b"secret")).is_err(),
            "an HMAC secret is not an RSA key"
        );
    }

    #[test]
    fn algorithms_this_server_does_not_use_are_refused() {
        for algorithm in [
            Algorithm::HS384,
            Algorithm::HS512,
            Algorithm::RS384,
            Algorithm::RS512,
            Algorithm::PS256,
            Algorithm::ES384,
            Algorithm::EdDSA,
        ] {
            assert!(
                matches!(
                    verifier(&algorithm, &DecodingKey::from_secret(b"secret"))
                        .map(|_| ())
                        .map_err(|e| e.into_kind()),
                    Err(ErrorKind::UnsupportedAlgorithm)
                ),
                "{algorithm:?} has no verifier here, so it must be refused, never defaulted"
            );
        }
    }

    #[test]
    fn decode_installs_the_provider_and_keeps_jsonwebtokens_checks() {
        #[derive(Serialize, serde::Deserialize)]
        struct Claims {
            exp: i64,
        }
        let past = Claims { exp: 1 };
        let token = encode(
            &Header::new(Algorithm::HS256),
            &past,
            &EncodingKey::from_secret(b"k"),
        )
        .expect("encode installs the provider before signing");
        let refused = decode::<Claims>(
            &token,
            &DecodingKey::from_secret(b"k"),
            &Validation::new(Algorithm::HS256),
        )
        .map(|_| ())
        .map_err(|e| e.into_kind());
        assert!(
            matches!(refused, Err(ErrorKind::ExpiredSignature)),
            "expiry is still jsonwebtoken's to check: {refused:?}"
        );
        let pinned = decode::<Claims>(
            &token,
            &DecodingKey::from_secret(b"k"),
            &Validation::new(Algorithm::RS256),
        )
        .map(|_| ())
        .map_err(|e| e.into_kind());
        assert!(
            matches!(pinned, Err(ErrorKind::InvalidAlgorithm)),
            "a token whose alg the validation does not name is refused before any key is used: {pinned:?}"
        );
    }
}
