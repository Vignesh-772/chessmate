Test-only RSA key pair, generated for this repository and used by nothing else.

`test_signing_key.pem` stands in for Google's or Apple's private key so the
JWKS verification path can be exercised end to end — issuer, audience, expiry,
key id and signature — without reaching the network or holding real credentials.

It is not a secret. It signs nothing outside these tests.
