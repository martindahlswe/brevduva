#!/usr/bin/env bash
# Makes the import-* test files in this folder: throwaway keys, certificates, PKCS#12 archives and CMS messages for the
# tests of certificate and key import (keys.rs, x509.rs, smime.rs). Nothing here is a real key or a real person.
#
# Needs OpenSSL 3 or later (for -not_before/-not_after, AES-GCM CMS and the legacy provider's RC2-40); the LibreSSL
# that ships with macOS is too old. Run from anywhere:
#
#     OPENSSL=/opt/homebrew/bin/openssl core/secure/testdata/make-import-fixtures.sh
#
# Every run makes new random keys, so the tests check what the files are, never their exact bytes.
set -euo pipefail

OPENSSL=${OPENSSL:-openssl}
out=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"

pw=import-test-password
o() { "$OPENSSL" "$@"; }

# --- a CA and Erin, an RSA user under it -------------------------------------------------------------------------
o req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 36500 \
    -subj "/CN=Brevduva Import Test CA" \
    -addext basicConstraints=critical,CA:TRUE -addext keyUsage=critical,keyCertSign,cRLSign
o genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out erin.key
o req -new -key erin.key -subj "/CN=Erin Example/emailAddress=erin@example.test" -out erin.csr

ext() { printf '%s\n' "$@" > ext.cnf; }
sign() { # sign <csr> <out> [extra x509 options...]
    local csr=$1 cert=$2
    shift 2
    o x509 -req -in "$csr" -CA ca.pem -CAkey ca.key -set_serial "0x$(o rand -hex 8)" -extfile ext.cnf "$@" -out "$cert"
}

# Erin's ordinary certificate: for signing and encrypting mail
ext "keyUsage=critical,digitalSignature,keyEncipherment" "extendedKeyUsage=emailProtection" "subjectAltName=email:erin@example.test"
sign erin.csr erin.pem -days 36500

# the same key in certificates that are no good now, or are restricted
sign erin.csr expired.pem -not_before 20200101000000Z -not_after 20210101000000Z
sign erin.csr future.pem -not_before 21250101000000Z -not_after 21260101000000Z
ext "keyUsage=critical,digitalSignature" "subjectAltName=email:erin@example.test"
sign erin.csr sign-only.pem -days 36500
ext "subjectAltName=email:erin@example.test"
sign erin.csr no-key-usage.pem -days 36500
ext "keyUsage=critical,digitalSignature,keyEncipherment" "extendedKeyUsage=serverAuth" "subjectAltName=email:erin@example.test"
sign erin.csr web-only.pem -days 36500
ext "keyUsage=critical,digitalSignature,keyEncipherment" "subjectAltName=DNS:www.example.test"
o req -new -key erin.key -subj "/CN=www.example.test" -out web.csr
sign web.csr no-email.pem -days 36500

cp erin.pem "$out/import-erin.pem"
cp ca.pem "$out/import-ca.pem"
for c in expired future sign-only no-key-usage web-only no-email; do
    cat "$c.pem" erin.key > "$out/import-erin-$c.pem"
done

# --- PKCS#12 archives ---------------------------------------------------------------------------------------------
# modern: PBES2 with PBKDF2-SHA256 and AES-256-CBC, HMAC-SHA256 MAC, with the CA
o pkcs12 -export -inkey erin.key -in erin.pem -certfile ca.pem -name erin -passout "pass:$pw" \
    -keypbe AES-256-CBC -certpbe AES-256-CBC -macalg sha256 -out "$out/import-aes256-chain.p12"
# the same without the CA
o pkcs12 -export -inkey erin.key -in erin.pem -name erin -passout "pass:$pw" \
    -keypbe AES-256-CBC -certpbe AES-256-CBC -macalg sha256 -out "$out/import-aes256.p12"
# legacy: 3DES for the key and the certificates, SHA-1 MAC
o pkcs12 -export -legacy -inkey erin.key -in erin.pem -certfile ca.pem -name erin -passout "pass:$pw" \
    -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-3DES -macalg sha1 -out "$out/import-3des-chain.p12"
# older still: 40-bit RC2 for the certificates (what Windows XP and old Firefox wrote), 3DES for the key
o pkcs12 -export -legacy -inkey erin.key -in erin.pem -name erin -passout "pass:$pw" \
    -keypbe PBE-SHA1-3DES -certpbe PBE-SHA1-RC2-40 -macalg sha1 -out "$out/import-rc2-40.p12"
# and 40-bit RC2 for the key too
o pkcs12 -export -legacy -inkey erin.key -in erin.pem -name erin -passout "pass:$pw" \
    -keypbe PBE-SHA1-RC2-40 -certpbe PBE-SHA1-RC2-40 -macalg sha1 -out "$out/import-rc2-40-key.p12"

# one iteration only, so the tests that damage them byte by byte run quickly: one without a MAC (OpenSSL then leaves
# the certificates unencrypted), and one with 40-bit RC2 throughout and a SHA-1 MAC
o pkcs12 -export -inkey erin.key -in erin.pem -certfile ca.pem -name erin -passout "pass:$pw" \
    -keypbe AES-256-CBC -certpbe AES-256-CBC -iter 1 -nomac -out "$out/import-aes256-nomac.p12"
o pkcs12 -export -legacy -inkey erin.key -in erin.pem -name erin -passout "pass:$pw" \
    -keypbe PBE-SHA1-RC2-40 -certpbe PBE-SHA1-RC2-40 -macalg sha1 -iter 1 -out "$out/import-rc2-40-iter1.p12"

# --- PEM private keys ---------------------------------------------------------------------------------------------
cp erin.key "$out/import-key-rsa-pkcs8.pem"
o pkcs8 -topk8 -in erin.key -v2 aes-256-cbc -v2prf hmacWithSHA256 -passout "pass:$pw" -out "$out/import-key-rsa-pkcs8-aes256.pem"
o pkcs8 -topk8 -in erin.key -v2 des3 -v2prf hmacWithSHA1 -passout "pass:$pw" -out "$out/import-key-rsa-pkcs8-des3.pem"
o pkcs8 -topk8 -in erin.key -v1 PBE-SHA1-3DES -passout "pass:$pw" -out "$out/import-key-rsa-pkcs8-pkcs12-3des.pem"
o pkcs8 -topk8 -in erin.key -v2 aes-128-cbc -iter 2000000 -passout "pass:$pw" -out "$out/import-key-rsa-pkcs8-costly.pem"
o rsa -in erin.key -traditional -out "$out/import-key-rsa-pkcs1.pem"
o rsa -in erin.key -traditional -aes256 -passout "pass:$pw" -out "$out/import-key-rsa-pkcs1-aes256.pem"
o rsa -in erin.key -traditional -des3 -passout "pass:$pw" -out "$out/import-key-rsa-pkcs1-des3.pem"

o genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out ec.key
cp ec.key "$out/import-key-ec-pkcs8.pem"
o pkcs8 -topk8 -in ec.key -v2 aes-256-cbc -passout "pass:$pw" -out "$out/import-key-ec-pkcs8-aes256.pem"
o ec -in ec.key -out "$out/import-key-ec-sec1.pem"
o ec -in ec.key -aes128 -passout "pass:$pw" -out "$out/import-key-ec-sec1-aes128.pem"

# --- CMS messages to Erin -----------------------------------------------------------------------------------------
printf 'Content-Type: text/plain\r\n\r\nSealed for Erin.\r\n' > msg.txt
o cms -encrypt -binary -in msg.txt -aes-256-gcm -outform DER -out "$out/import-erin-aes256gcm.cms" erin.pem
o cms -encrypt -binary -in msg.txt -aes-128-gcm -outform DER -out "$out/import-erin-aes128gcm.cms" erin.pem
o cms -encrypt -binary -in msg.txt -aes-128-cbc -outform DER -out "$out/import-erin-aes128cbc.cms" erin.pem
