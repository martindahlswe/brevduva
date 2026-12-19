# Test data for brevduva-secure

Everything in this folder is throwaway test material: keys made for the tests, certificates for made-up people at
`example.org` and `example.test`, and no real person's key or certificate. The private keys are published here on
purpose and protect nothing. Never use them for anything else.

- `ec-*.pem`, `rsa-2048.pem`: a certificate and its private key per key type (signing and encrypting).
- `smime-chain.pem`, `smime-dave.pem`, `smime-test-*.pem`: certificate chains for the trust rules.
- `rob.asc`, `rob-revoked.asc`: OpenPGP keys.
- `import-*`: files for the tests of importing certificates and keys, made by `make-import-fixtures.sh` (OpenSSL 3
  or later; see the script). Erin Example (`erin@example.test`) has one RSA key under the Brevduva Import Test CA,
  found in PKCS#12 archives (AES-256, 3DES and 40-bit RC2), PEM keys (PKCS#8 plain and encrypted, PKCS#1 and SEC1
  with OpenSSL's old encryption headers), certificates that are expired, not yet valid, or restricted, and CMS
  messages encrypted to her. The password of every protected one is `import-test-password`.
