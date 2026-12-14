# Test-only TLS fixtures

`localhost-cert.der` is a self-signed P-256 certificate for the DNS name `localhost`.
`localhost-key.der` is its unencrypted PKCS8 private key. Both files are public,
test-only fixtures; never use this key or trust this certificate in production.

They are included only by the HTTP client's `cfg(test)` loopback TLS smoke. Tests
need no OpenSSL executable and do not change the production TLS root store.
