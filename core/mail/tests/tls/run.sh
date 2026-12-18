#!/usr/bin/env bash
# Signs in over IMAPS and over STARTTLS against a real Dovecot with TLS on (the NCMail test stack has neither), with
# Brevduva's IMAP session and its ACL line client, and to its mail submission (SMTP) over TLS and over STARTTLS. A
# throwaway certificate authority is made for the run and trusted by the test build only; the check that a certificate
# from an unknown authority is refused runs too. Needs Docker (the
# test stack's Dovecot image) and openssl. From the repository: core/mail/tests/tls/run.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
work=$(mktemp -d)
name=brevduva-tls-test
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT

# the authority, and the server's certificate for localhost and 127.0.0.1
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=Brevduva TLS test CA" \
  -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign" \
  -keyout "$work/ca.key" -out "$work/ca.pem" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj "/CN=localhost" -keyout "$work/server.key" -out "$work/server.csr" 2>/dev/null
printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\n' > "$work/ext"
openssl x509 -req -in "$work/server.csr" -CA "$work/ca.pem" -CAkey "$work/ca.key" -CAcreateserial -days 2 \
  -extfile "$work/ext" -out "$work/server.pem" 2>/dev/null
echo 'u@example.test:{PLAIN}test' > "$work/users"
chmod 644 "$work"/*

# twice: as the server is, then with IMAP COMPRESS=DEFLATE on too (dovecot-compress.conf)
for compress in 0 1; do
  conf=dovecot.conf
  [ "$compress" = 1 ] && conf=dovecot-compress.conf
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker run -d --name "$name" --platform linux/amd64 \
    -p 127.0.0.1:12143:143 -p 127.0.0.1:12993:993 -p 127.0.0.1:12587:587 -p 127.0.0.1:12465:465 \
    -v "$here/$conf:/etc/dovecot/dovecot.conf:ro" -v "$here/dovecot.conf:/etc/dovecot/dovecot-tls.conf:ro" \
    -v "$work:/etc/dovecot/tls:ro" --tmpfs /srv/vmail:uid=1000,gid=1000 \
    dovecot/dovecot:2.3-latest@sha256:547d28f9a893c93a1d2f6dc164880cd7bfa74009106dfa46b36a6a2ee636d921 >/dev/null
  for _ in $(seq 1 60); do
    if (exec 3<>/dev/tcp/127.0.0.1/12993) 2>/dev/null; then break; fi
    sleep 0.5
  done
  sleep 1

  (cd "$root" && BREVDUVA_TLS_TEST_CA="$work/ca.pem" BREVDUVA_TLS_TEST_COMPRESS=$compress \
    cargo test --offline -p brevduva-mail tls_against_dovecot -- --ignored --nocapture)
done
