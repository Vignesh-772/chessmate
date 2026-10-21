use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use base64::Engine as _;
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::{DecodePrivateKey as _, EncodePublicKey as _};

use super::*;

/// A fixed key: deterministic, so the test needs no randomness.
fn signing_key() -> SigningKey {
    SigningKey::from_bytes(&[7u8; 32].into()).expect("a valid scalar")
}

/// A signature in the form AdMob sends it: DER, web-safe base64.
fn sign(content: &str, key: &SigningKey) -> String {
    let signature: Signature = key.sign(content.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature.to_der().as_bytes())
}

/// A callback signed the way AdMob signs: the content, then the signature and
/// key id as the last two parameters.
fn signed(content: &str, key: &SigningKey, key_id: u64) -> String {
    format!("{content}&signature={}&key_id={key_id}", sign(content, key))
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
        Ok(SsvCallback {
            ad_unit: Some("1234567890".to_owned()),
            custom_data: Some("TICKET".to_owned()),
            transaction_id: Some("18fa792de1bca816048293fc71035638".to_owned()),
        }),
        "a genuine AdMob callback must be accepted, and say what it signed"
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
        SsvVerifier::new(SsvMode::InsecureDev)
            .verify(CONTENT)
            .map(|c| c.custom_data),
        Ok(Some("TICKET".to_owned())),
        "ADS_SSV_MODE=insecure-dev skips the check for local runs"
    );
}

// ---- parity with Google's reference verifier ---------------------------------
//
// Tink's RewardedAdsVerifier is what the AdMob SSV documentation points to.
// These are its own test cases (RewardedAdsVerifierTest.java), with its
// sample key pair, so the two read a callback the same way.

/// Tink's sample Google key file.
const GOOGLE_SAMPLE_KEYS: &str = r#"{"keys":[{"keyId":1234,"base64":"MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEPYnHwS8uegWAewQtlxizmLFynwHcxRT1PK07cDA6/C4sXrVI1SzZCUx8U8S0LjMrT6ird/VW7be3Mz6t/srtRQ=="}]}"#;

/// The private half of [`GOOGLE_SAMPLE_KEYS`], PKCS#8, from the same test.
const GOOGLE_SAMPLE_PRIVATE_KEY: &str = "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgZj/Dldxz8fvKVF5OTeAtK6tY3G1McmvhMppe6ayW6GahRANCAAQ9icfBLy56BYB7BC2XGLOYsXKfAdzFFPU8rTtwMDr8LixetUjVLNkJTHxTxLQuMytPqKt39Vbtt7czPq3+yu1F";

fn google_sample_signer() -> SigningKey {
    let der = base64::engine::general_purpose::STANDARD
        .decode(GOOGLE_SAMPLE_PRIVATE_KEY)
        .unwrap();
    SigningKey::from_pkcs8_der(&der).expect("Tink's sample private key")
}

fn google_sample_verifier(keys: &str) -> SsvVerifier {
    let verifier = SsvVerifier::new(SsvMode::Verify);
    verifier.adopt(parse_keys(keys).expect("Tink's sample key file parses"));
    verifier
}

#[test]
fn googles_sample_callback_verifies() {
    // testShouldVerify: "https://publisher.com/blah?foo1=bar1&foo2=bar2".
    let query = signed("foo1=bar1&foo2=bar2", &google_sample_signer(), 1234);
    assert!(
        google_sample_verifier(GOOGLE_SAMPLE_KEYS)
            .verify(&query)
            .is_ok(),
        "Google's own sample must verify: {query}"
    );
}

#[test]
fn a_key_id_beyond_a_32_bit_int_verifies() {
    // testShouldVerifyIfKeyIdIsLargerThanMaxInt.
    let key_id = u64::from(u32::MAX) + 1;
    let keys = GOOGLE_SAMPLE_KEYS.replace("1234", &key_id.to_string());
    let query = signed("foo1=bar1&foo2=bar2", &google_sample_signer(), key_id);
    assert!(google_sample_verifier(&keys).verify(&query).is_ok());
}

#[test]
fn the_signature_covers_the_query_decoded_as_googles_verifier_reads_it() {
    // testShouldVerifyWithEncodedUrl: the URL carries
    // foo=hello%20world&bar=user%40gmail.com, and the signature is over
    // "foo=hello world&bar=user@gmail.com".
    let signature = sign(
        "foo=hello world&bar=user@gmail.com",
        &google_sample_signer(),
    );
    let query = format!("foo=hello%20world&bar=user%40gmail.com&signature={signature}&key_id=1234");
    assert!(
        google_sample_verifier(GOOGLE_SAMPLE_KEYS)
            .verify(&query)
            .is_ok(),
        "a reward item with a space would otherwise fail every callback"
    );

    // The same rule on an AdMob-shaped callback: a reward named "Room Card".
    let decoded = CONTENT.replace("reward_item=coins", "reward_item=Room Card");
    let query = format!(
        "{}&signature={}&key_id=3335741209",
        decoded.replace(' ', "%20"),
        sign(&decoded, &signing_key())
    );
    assert!(verifier().verify(&query).is_ok(), "{query}");
}

#[test]
fn a_signature_over_the_still_encoded_query_is_refused_as_googles_verifier_refuses_it() {
    let raw = "foo=hello%20world&bar=user%40gmail.com";
    let query = signed(raw, &google_sample_signer(), 1234);
    assert_eq!(
        google_sample_verifier(GOOGLE_SAMPLE_KEYS).verify(&query),
        Err(SsvError::BadSignature),
        "Google signs the decoded query; bytes it never signed are not trusted"
    );
}

#[test]
fn any_changed_byte_of_the_signed_content_breaks_it() {
    // testShouldFailIfSignedMessageWasChanged.
    let content = "foo1=bar1&foo2=bar2";
    let query = signed(content, &google_sample_signer(), 1234);
    let verifier = google_sample_verifier(GOOGLE_SAMPLE_KEYS);
    for at in 0..content.len() {
        let mut bytes = query.clone().into_bytes();
        bytes[at] = if bytes[at] == b'x' { b'y' } else { b'x' };
        let changed = String::from_utf8(bytes).unwrap();
        assert!(
            verifier.verify(&changed).is_err(),
            "byte {at} changed must not verify: {changed}"
        );
    }
}

#[test]
fn signature_and_key_id_must_be_the_last_two_parameters() {
    // testShouldFailWithoutSignature, ...WithoutKeyId and
    // ...WithSignatureAndKeyIdNotTheLastParameters (1 and 2).
    let verifier = google_sample_verifier(GOOGLE_SAMPLE_KEYS);
    let good = signed("foo1=bar1&foo2=bar2", &google_sample_signer(), 1234);
    for query in [
        "foo1=bar1&foo2=bar2".to_owned(),
        "foo1=bar1&foo2=bar2&signature=foo".to_owned(),
        "signature=".to_owned(),
        "signature=foo&key_id=123bar=baz".to_owned(),
        format!("{good}&extra=1"),
        good.replace("&key_id=", "&keyid="),
    ] {
        assert_eq!(
            verifier.verify(&query),
            Err(SsvError::Unsigned),
            "refused as Tink refuses it: {query}"
        );
    }
}

#[test]
fn a_stray_percent_sign_is_refused_not_guessed_at() {
    let query =
        signed(CONTENT, &signing_key(), 3_335_741_209).replace("reward_item", "reward%2_item");
    assert_eq!(verifier().verify(&query), Err(SsvError::Malformed));
}

#[test]
fn the_parameters_acted_on_are_the_ones_the_signature_covers() {
    // %3D is '=' once decoded, so this URL decodes to exactly the signed
    // content and verifies, but a parser reading the URL itself would see no
    // ad_unit at all. The callback must say what was signed.
    let signature = sign(CONTENT, &signing_key());
    let query = format!(
        "{}&signature={signature}&key_id=3335741209",
        CONTENT.replace("ad_unit=", "ad_unit%3D")
    );
    assert_eq!(
        verifier().verify(&query).map(|c| c.ad_unit),
        Ok(Some("1234567890".to_owned()))
    );
}

#[test]
fn a_parameter_smuggled_into_another_value_is_refused() {
    // An app sets its SSV user id to "x&ad_unit=999". Google signs the
    // decoded query, in which that reads as a second ad_unit: someone else's
    // rewarded unit passing itself off as ours.
    let content = format!("{CONTENT}&user_id=x&ad_unit=999");
    let query = signed(&content, &signing_key(), 3_335_741_209);
    assert_eq!(
        verifier().verify(&query),
        Err(SsvError::Ambiguous("ad_unit")),
        "AdMob sends each parameter once"
    );
}

// ---- keys we do not hold yet ------------------------------------------------

/// A stand-in for gstatic serving `body`, and how often it was asked.
async fn key_server(body: String) -> (String, Arc<AtomicUsize>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counted = hits.clone();
    let app = axum::Router::new().route(
        "/keys.json",
        axum::routing::get(move || {
            counted.fetch_add(1, Ordering::SeqCst);
            let body = body.clone();
            async move { body }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/keys.json", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (url, hits)
}

#[tokio::test]
async fn a_callback_signed_with_a_key_we_lack_fetches_the_keys_and_verifies() {
    let (url, hits) = key_server(key_file(&signing_key(), 3_335_741_209)).await;
    // Holding no keys at all: the boot fetch failed, or Google rotated.
    let verifier = SsvVerifier::new(SsvMode::Verify).with_keys_url(url);
    let query = signed(CONTENT, &signing_key(), 3_335_741_209);
    assert!(
        verifier.verify_fetching(&query).await.is_ok(),
        "a new key is picked up by its first callback, not by the next hourly refresh"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert!(verifier.verify_fetching(&query).await.is_ok());
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "a key we hold needs no fetch"
    );
}

#[tokio::test]
async fn forged_key_ids_fetch_the_key_file_at_most_once_a_minute() {
    let (url, hits) = key_server(key_file(&signing_key(), 3_335_741_209)).await;
    let verifier = SsvVerifier::new(SsvMode::Verify).with_keys_url(url);
    for forged in [41, 42, 43] {
        let query = signed(CONTENT, &signing_key(), forged);
        assert_eq!(
            verifier.verify_fetching(&query).await,
            Err(SsvError::UnknownKey(forged))
        );
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "a stream of made-up key ids must not have us hammer gstatic"
    );
}
