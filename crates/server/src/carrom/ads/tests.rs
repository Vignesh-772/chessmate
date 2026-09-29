use base64::Engine as _;
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::EncodePublicKey as _;

use super::*;

/// A fixed key: deterministic, so the test needs no randomness.
fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32].into()).expect("a valid scalar")
}

/// A callback signed the way AdMob signs: the content, then the signature and
/// key id as the last two parameters.
fn signed(content: &str, key: &SigningKey, key_id: u64) -> String {
    let signature: Signature = key.sign(content.as_bytes());
    let encoded =
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature.to_der().as_bytes());
    format!("{content}&signature={encoded}&key_id={key_id}")
}

fn key_file(key: &SigningKey, key_id: u64) -> String {
    let der = key.verifying_key().to_public_key_der().unwrap();
    let base64 = base64::engine::general_purpose::STANDARD.encode(der.as_bytes());
    format!(r#"{{"keys":[{{"keyId":{key_id},"pem":"unused","base64":"{base64}"}}]}}"#)
}

const CONTENT: &str = "ad_network=5450213213286189855&ad_unit=1234567890&custom_data=TICKET&reward_amount=1&reward_item=coins&timestamp=1507770365237823&transaction_id=18fa792de1bca816048293fc71035638";

fn verifier() -> SsvVerifier {
    let verifier = SsvVerifier::new(SsvMode::Verify);
    verifier.adopt(
        parse_keys(&key_file(&signing_key(), 3_335_741_209))
            .expect("the published key-file shape parses"),
    );
    verifier
}

#[test]
fn a_callback_signed_with_a_published_key_verifies() {
    let query = signed(CONTENT, &signing_key(), 3_335_741_209);
    assert_eq!(
        verifier().verify(&query),
        Ok(()),
        "a genuine AdMob callback must be accepted"
    );
}

#[test]
fn a_tampered_callback_is_refused() {
    let query = signed(CONTENT, &signing_key(), 3_335_741_209)
        .replace("reward_amount=1", "reward_amount=9");
    assert_eq!(
        verifier().verify(&query),
        Err(SsvError::BadSignature),
        "changing any signed parameter must break the signature"
    );
}

#[test]
fn a_callback_signed_by_someone_else_is_refused() {
    let forger = SigningKey::from_bytes(&[9u8; 32].into()).unwrap();
    let query = signed(CONTENT, &forger, 3_335_741_209);
    assert_eq!(verifier().verify(&query), Err(SsvError::BadSignature));
}

#[test]
fn an_unknown_key_id_says_so_rather_than_looking_like_forgery() {
    let query = signed(CONTENT, &signing_key(), 42);
    assert_eq!(
        verifier().verify(&query),
        Err(SsvError::UnknownKey(42)),
        "a rotated key is a refresh problem, and the log must say which"
    );
}

#[test]
fn an_unsigned_callback_is_refused_unless_insecure_dev_is_asked_for() {
    assert_eq!(verifier().verify(CONTENT), Err(SsvError::Unsigned));
    assert_eq!(
        SsvVerifier::new(SsvMode::InsecureDev).verify(CONTENT),
        Ok(()),
        "ADS_SSV_MODE=insecure-dev skips the check for local runs"
    );
}
