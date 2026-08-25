//! Exercises the identity-token path end to end against a real RS256 signature.
//!
//! The test fixtures include a throwaway RSA key pair standing in for Google's
//! or Apple's. That lets every check run for real — key id, signature, issuer,
//! audience and expiry — without network access or real credentials, which is
//! what makes this worth having rather than a mock that agrees with itself.

use chrono::{Duration, Utc};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::Serialize;
use server::auth::verifier::{Jwks, OidcVerifier, VerifyError};

const ISSUER: &str = "https://accounts.google.com";
const AUDIENCE: &str = "chessmate-test-client-id";

#[derive(Serialize)]
struct TestClaims {
    iss: String,
    aud: String,
    sub: String,
    exp: i64,
    iat: i64,
    name: Option<String>,
}

fn signing_key() -> EncodingKey {
    let pem = include_bytes!("fixtures/test_signing_key.pem");
    EncodingKey::from_rsa_pem(pem).expect("fixture key should parse")
}

fn jwks() -> Jwks {
    serde_json::from_str(include_str!("fixtures/test_jwks.json")).expect("fixture jwks")
}

fn verifier() -> OidcVerifier {
    OidcVerifier::new(
        "google",
        vec![ISSUER.to_owned()],
        vec![AUDIENCE.to_owned()],
        jwks(),
    )
}

fn token_with(kid: &str, claims: TestClaims) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some(kid.to_owned());
    encode(&header, &claims, &signing_key()).expect("should sign")
}

fn valid_claims() -> TestClaims {
    let now = Utc::now();
    TestClaims {
        iss: ISSUER.to_owned(),
        aud: AUDIENCE.to_owned(),
        sub: "google-subject-12345".to_owned(),
        exp: (now + Duration::hours(1)).timestamp(),
        iat: now.timestamp(),
        name: Some("Ada".to_owned()),
    }
}

#[test]
fn a_properly_signed_token_yields_an_identity() {
    let token = token_with("test-key-1", valid_claims());
    let identity = verifier().verify(&token).expect("should verify");
    assert_eq!(identity.provider, "google");
    assert_eq!(identity.subject, "google-subject-12345");
    assert_eq!(identity.display_name.as_deref(), Some("Ada"));
}

#[test]
fn a_token_from_another_issuer_is_rejected() {
    let token = token_with(
        "test-key-1",
        TestClaims {
            iss: "https://evil.example".to_owned(),
            ..valid_claims()
        },
    );
    assert_eq!(verifier().verify(&token), Err(VerifyError::WrongIssuer));
}

#[test]
fn a_token_for_another_application_is_rejected() {
    // Someone else's Google client id, correctly signed by Google. Without the
    // audience check this would be a complete account takeover.
    let token = token_with(
        "test-key-1",
        TestClaims {
            aud: "some-other-app".to_owned(),
            ..valid_claims()
        },
    );
    assert_eq!(verifier().verify(&token), Err(VerifyError::WrongAudience));
}

#[test]
fn an_expired_token_is_rejected() {
    let now = Utc::now();
    let token = token_with(
        "test-key-1",
        TestClaims {
            exp: (now - Duration::hours(2)).timestamp(),
            iat: (now - Duration::hours(3)).timestamp(),
            ..valid_claims()
        },
    );
    assert_eq!(verifier().verify(&token), Err(VerifyError::Expired));
}

#[test]
fn a_token_naming_an_unknown_key_is_rejected() {
    let token = token_with("some-key-we-have-never-seen", valid_claims());
    assert_eq!(verifier().verify(&token), Err(VerifyError::UnknownKey));
}

#[test]
fn a_tampered_payload_breaks_the_signature() {
    let token = token_with("test-key-1", valid_claims());
    let mut parts: Vec<String> = token.split('.').map(str::to_owned).collect();

    // Swap the subject for somebody else's, leaving the signature untouched.
    use base64::Engine as _;
    let forged = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(
        serde_json::to_vec(&serde_json::json!({
            "iss": ISSUER,
            "aud": AUDIENCE,
            "sub": "somebody-elses-account",
            "exp": (Utc::now() + Duration::hours(1)).timestamp(),
            "iat": Utc::now().timestamp(),
        }))
        .unwrap(),
    );
    parts[1] = forged;

    assert_eq!(
        verifier().verify(&parts.join(".")),
        Err(VerifyError::BadSignature)
    );
}

#[test]
fn a_token_with_no_name_still_verifies() {
    // Apple omits the name after the first sign-in.
    let token = token_with(
        "test-key-1",
        TestClaims {
            name: None,
            ..valid_claims()
        },
    );
    let identity = verifier().verify(&token).expect("should verify");
    assert!(identity.display_name.is_none());
}
