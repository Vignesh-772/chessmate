//! Exercises the identity-token path end to end against a real RS256 signature.
//!
//! The test fixtures include a throwaway RSA key pair standing in for Google's
//! or Apple's. That lets every check run for real — key id, signature, issuer,
//! audience and expiry — without network access or real credentials, which is
//! what makes this worth having rather than a mock that agrees with itself.

use chrono::{Duration, Utc};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::Serialize;
use server::auth::jwt_crypto::encode;
use server::auth::verifier::{APPLE_ISSUER, Jwks, OidcVerifier, VerifyError};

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

// ---- key rotation ---------------------------------------------------------

#[test]
fn a_verifier_started_with_no_keys_rejects_everything_until_it_has_some() {
    // The boot path deliberately builds the verifier with an empty key set when
    // Google cannot be reached, rather than refusing to start. This is what
    // that state does: rejects, and says which check failed, rather than
    // accepting anything or panicking.
    let verifier = OidcVerifier::google(vec![AUDIENCE.to_owned()], Jwks { keys: vec![] });
    let token = token_with("test-key-1", valid_claims());

    assert_eq!(verifier.key_count(), 0);
    assert_eq!(
        verifier.verify(&token),
        Err(VerifyError::UnknownKey),
        "with no keys there is nothing to check a signature against"
    );
}

#[test]
fn adopting_a_fresh_key_set_makes_a_previously_unknown_key_work() {
    // The whole point of the refresher. Google rotates its signing keys, so a
    // set fetched at boot starts rejecting real tokens days later; without this
    // the only fix is a redeploy, and nothing in the logs says why.
    let verifier = OidcVerifier::google(vec![AUDIENCE.to_owned()], Jwks { keys: vec![] });
    let token = token_with("test-key-1", valid_claims());
    assert_eq!(verifier.verify(&token), Err(VerifyError::UnknownKey));

    verifier.adopt(jwks());

    let identity = verifier
        .verify(&token)
        .expect("the key it was signed with is now held");
    assert_eq!(identity.subject, "google-subject-12345");
    assert_eq!(verifier.key_count(), 1);
}

#[test]
fn both_spellings_of_googles_issuer_are_accepted() {
    // Google mints id tokens with either `accounts.google.com` or
    // `https://accounts.google.com` and which one arrives is not up to us.
    // Accepting only the URL form rejects real tokens as WrongIssuer.
    let verifier = OidcVerifier::google(vec![AUDIENCE.to_owned()], jwks());

    for issuer in ["https://accounts.google.com", "accounts.google.com"] {
        let token = token_with(
            "test-key-1",
            TestClaims {
                iss: issuer.to_owned(),
                ..valid_claims()
            },
        );
        assert!(
            verifier.verify(&token).is_ok(),
            "`{issuer}` is a valid Google issuer"
        );
    }
}

#[test]
fn every_configured_client_id_is_an_acceptable_audience() {
    // Android tokens are minted for the web client id and iOS tokens for the
    // iOS one. Listing a single audience is the misconfiguration that makes
    // sign-in work on one platform and fail on the other.
    let android = "web-client-id.apps.googleusercontent.com";
    let ios = "ios-client-id.apps.googleusercontent.com";
    let verifier = OidcVerifier::google(vec![android.to_owned(), ios.to_owned()], jwks());

    for audience in [android, ios] {
        let token = token_with(
            "test-key-1",
            TestClaims {
                aud: audience.to_owned(),
                ..valid_claims()
            },
        );
        assert!(
            verifier.verify(&token).is_ok(),
            "`{audience}` is one of this deployment's client ids"
        );
    }

    // And somebody else's client id still is not.
    let other = token_with(
        "test-key-1",
        TestClaims {
            aud: "someone-elses-client-id".to_owned(),
            ..valid_claims()
        },
    );
    assert_eq!(verifier.verify(&other), Err(VerifyError::WrongAudience));
}

const BUNDLE_ID: &str = "in.vickapp.chessmate";

fn apple_verifier() -> OidcVerifier {
    OidcVerifier::apple(vec![BUNDLE_ID.to_owned()], jwks())
}

fn apple_claims() -> TestClaims {
    TestClaims {
        iss: APPLE_ISSUER.to_owned(),
        aud: BUNDLE_ID.to_owned(),
        sub: "001234.abcdef0123456789.0042".to_owned(),
        // Apple never puts a name in the token.
        name: None,
        ..valid_claims()
    }
}

#[test]
fn an_apple_token_minted_for_the_bundle_id_is_an_apple_identity() {
    let identity = apple_verifier()
        .verify(&token_with("test-key-1", apple_claims()))
        .expect("an Apple token for this bundle id should verify");
    assert_eq!(
        (identity.provider.as_str(), identity.subject.as_str()),
        ("apple", "001234.abcdef0123456789.0042"),
        "an Apple sign-in must land on the apple identity, keyed by Apple's subject"
    );
}

#[test]
fn a_google_token_is_not_an_apple_identity() {
    // Same keys on purpose: only the issuer separates the two providers here,
    // and a token Google minted must never sign somebody in as an Apple user.
    let google = token_with(
        "test-key-1",
        TestClaims {
            aud: BUNDLE_ID.to_owned(),
            ..valid_claims()
        },
    );
    assert_eq!(
        apple_verifier().verify(&google),
        Err(VerifyError::WrongIssuer),
        "the Apple verifier must refuse a token Apple did not issue"
    );
}

/// Claims with an email attached, for the address rules below.
#[derive(Serialize)]
struct EmailClaims {
    #[serde(flatten)]
    base: TestClaims,
    email: String,
    email_verified: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    is_private_email: Option<serde_json::Value>,
}

fn email_token(
    base: TestClaims,
    email: &str,
    verified: serde_json::Value,
    private: Option<serde_json::Value>,
) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-key-1".to_owned());
    let claims = EmailClaims {
        base,
        email: email.to_owned(),
        email_verified: verified,
        is_private_email: private,
    };
    encode(&header, &claims, &signing_key()).expect("should sign")
}

#[test]
fn a_verified_email_is_carried_lower_cased() {
    let token = email_token(
        valid_claims(),
        "Ada@Example.com",
        serde_json::json!(true),
        None,
    );
    assert_eq!(
        verifier()
            .verify(&token)
            .expect("should verify")
            .verified_email
            .as_deref(),
        Some("ada@example.com"),
        "a verified address is what joins a second provider to the account"
    );
}

#[test]
fn an_unverified_email_is_never_carried() {
    let token = email_token(
        valid_claims(),
        "ada@example.com",
        serde_json::json!(false),
        None,
    );
    assert_eq!(
        verifier()
            .verify(&token)
            .expect("should verify")
            .verified_email,
        None,
        "an address nobody verified must never reach somebody else's account"
    );
}

#[test]
fn apple_saying_verified_as_a_string_still_counts() {
    let token = email_token(
        apple_claims(),
        "ada@example.com",
        serde_json::json!("true"),
        None,
    );
    assert_eq!(
        apple_verifier()
            .verify(&token)
            .expect("should verify")
            .verified_email
            .as_deref(),
        Some("ada@example.com"),
        "Apple sends email_verified as the string \"true\""
    );
}

#[test]
fn an_apple_relay_address_is_never_carried() {
    let token = email_token(
        apple_claims(),
        "x7f2@privaterelay.appleid.com",
        serde_json::json!("true"),
        Some(serde_json::json!("true")),
    );
    assert_eq!(
        apple_verifier()
            .verify(&token)
            .expect("should verify")
            .verified_email,
        None,
        "a relay address is per app, so it can only ever match by accident"
    );
}

// ---- Sign in with Apple's nonce ---------------------------------------------

const APPLE_AUDIENCE: &str = "in.vickyapp.carromguys";

fn apple_token(nonce_claim: Option<String>) -> (String, i64) {
    let exp = (Utc::now() + Duration::minutes(10)).timestamp();
    let mut claims = serde_json::json!({
        "iss": server::auth::verifier::APPLE_ISSUER,
        "aud": APPLE_AUDIENCE,
        "sub": "001234.apple-subject.0042",
        "exp": exp,
        "iat": Utc::now().timestamp(),
        "name": "Not A Name We Use",
    });
    if let Some(nonce) = nonce_claim {
        claims["nonce"] = serde_json::json!(nonce);
    }
    let mut header = Header::new(Algorithm::RS256);
    header.kid = Some("test-key-1".to_owned());
    (encode(&header, &claims, &signing_key()).unwrap(), exp)
}

#[test]
fn an_apple_token_must_carry_the_hash_of_this_requests_nonce() {
    use server::auth::verifier::nonce_hash;
    let verifier = OidcVerifier::apple(vec![APPLE_AUDIENCE.to_owned()], jwks());
    let raw = "a-raw-nonce-32-bytes-base64url-xyz";
    let (token, exp) = apple_token(Some(nonce_hash(raw)));
    let signed_in = verifier
        .verify_nonced(&token, raw)
        .expect("the token names this request's nonce");
    assert_eq!(signed_in.identity.provider, "apple");
    assert_eq!(signed_in.identity.subject, "001234.apple-subject.0042");
    assert_eq!(
        signed_in.identity.display_name, None,
        "an account's name is never taken from the token"
    );
    assert_eq!(
        signed_in.audience, APPLE_AUDIENCE,
        "the client id Apple's token endpoint wants back"
    );
    assert_eq!(signed_in.expires_at, exp, "how long the nonce stays spent");

    assert_eq!(
        verifier.verify_nonced(&token, "another-nonce"),
        Err(VerifyError::WrongNonce),
        "a token lifted from another sign-in"
    );
    assert_eq!(
        verifier.verify_nonced(&token, ""),
        Err(VerifyError::WrongNonce),
        "no nonce sent"
    );
    assert_eq!(
        verifier.verify_nonced(&token, &nonce_hash(raw)),
        Err(VerifyError::WrongNonce),
        "the hash itself is what the token shows; sending it proves nothing"
    );
    let (bare, _) = apple_token(None);
    assert_eq!(
        verifier.verify_nonced(&bare, raw),
        Err(VerifyError::WrongNonce),
        "a token with no nonce fails"
    );
}

#[test]
fn the_nonce_hash_is_lowercase_hex_sha256() {
    assert_eq!(
        server::auth::verifier::nonce_hash("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "what the app asks Apple to put in the token"
    );
}

#[test]
fn a_nonced_apple_token_reports_its_verified_address_as_a_plain_one_does() {
    // The verifier says what Apple vouched for however the token is checked.
    // Whether an address may join two accounts is each app's rule
    // (`accounts::EmailJoining`), and carrom's is never.
    use server::auth::verifier::nonce_hash;
    let verifier = OidcVerifier::apple(vec![APPLE_AUDIENCE.to_owned()], jwks());
    let raw = "another-raw-nonce-for-the-address";
    let now = Utc::now().timestamp();
    let token = |email: &str, private: &str| {
        let claims = serde_json::json!({
            "iss": APPLE_ISSUER,
            "aud": APPLE_AUDIENCE,
            "sub": "001234.apple-subject.0042",
            "exp": now + 600,
            "iat": now,
            "nonce": nonce_hash(raw),
            "email": email,
            "email_verified": "true",
            "is_private_email": private,
        });
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("test-key-1".to_owned());
        encode(&header, &claims, &signing_key()).expect("should sign")
    };
    assert_eq!(
        verifier
            .verify_nonced(&token("Ada@Example.com", "false"), raw)
            .expect("should verify")
            .identity
            .verified_email
            .as_deref(),
        Some("ada@example.com"),
        "a nonced token's verified address reads exactly as a plain token's"
    );
    assert_eq!(
        verifier
            .verify_nonced(&token("x7f2@privaterelay.appleid.com", "true"), raw)
            .expect("should verify")
            .identity
            .verified_email,
        None,
        "a relay address is never carried, nonced or not"
    );
}
