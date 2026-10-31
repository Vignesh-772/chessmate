Test-only RSA key pair, generated for this repository and used by nothing else.

`test_signing_key.pem` stands in for Google's or Apple's private key so the
JWKS verification path can be exercised end to end — issuer, audience, expiry,
key id and signature — without reaching the network or holding real credentials.

It is not a secret. It signs nothing outside these tests.

`test_apple_key.p8` and `test_apple_key.pub.pem` are a test-only P-256 key
pair in the shape of a Sign in with Apple key (`.p8`). The carrom account
tests sign Apple's client secret with it and a stand-in for Apple's token and
revoke endpoints checks the signature with the public half. It is not a secret
either, and no Apple account knows it.
