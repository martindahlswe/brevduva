#!/usr/bin/env bash
# IMAP COMPRESS=DEFLATE (RFC 4978) against a real Dovecot that offers it, with no TLS: signing in, a first sync's
# commands, a message of more than 1 MB saved and read back, NOTIFY and IDLE, and the ACL client. The same flows run
# against a server without compression when BREVDUVA_PLAIN_TEST is set to host:port:user (the test stack's Dovecot, for
# example 127.0.0.1:11143:u51@example.test; the test removes what it saved there). Needs Docker (the test stack's
# Dovecot image). From the repository: core/mail/tests/compress/run.sh
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../../.." && pwd)
work=$(mktemp -d)
name=brevduva-compress-test
trap 'docker rm -f "$name" >/dev/null 2>&1 || true; rm -rf "$work"' EXIT
echo 'u@example.test:{PLAIN}test' > "$work/users"
chmod 644 "$work"/*

docker run -d --name "$name" --platform linux/amd64 -p 127.0.0.1:12243:143 \
  -v "$here/dovecot.conf:/etc/dovecot/dovecot.conf:ro" -v "$work:/etc/dovecot/test:ro" \
  --tmpfs /srv/vmail:uid=1000,gid=1000 \
  dovecot/dovecot:2.3-latest@sha256:547d28f9a893c93a1d2f6dc164880cd7bfa74009106dfa46b36a6a2ee636d921 >/dev/null
for _ in $(seq 1 60); do
  if (exec 3<>/dev/tcp/127.0.0.1/12243) 2>/dev/null; then break; fi
  sleep 0.5
done
sleep 1

cd "$root"
BREVDUVA_COMPRESS_TEST=127.0.0.1:12243:u@example.test cargo test --offline -p brevduva-mail compress_against_dovecot -- --ignored --nocapture
