# Security

Please report security problems privately through GitHub's
[private vulnerability reporting](https://github.com/martindahlswe/brevduva/security/advisories/new), not in a public
issue.

## What to include

- the Brevduva version (**About Brevduva**) and your system
- what an attacker can do, and what they need first (send you a mail, be on your network, run a program on your
  computer…)
- steps or a sample message that shows it. Use test accounts and made-up content: don't send real mail, passwords or
  keys.

The maintainer aims to reply within a week. Fixes ship as a patch release on the newest version
([docs/release-types.md](docs/release-types.md)).

## Scope

The whole app: the shell, the UI and the Rust core. Examples of what counts:

- a received message running script, loading remote content against your settings, or reaching the app's own
  functions
- a way to read stored passwords, keys or mail from outside the app
- anything that defeats OpenPGP or S/MIME signing, encryption or verification
- an update that installs without a valid signature (`docs/releasing.md`)
- prompt text in a mail making the on-device model do something other than produce text

Problems in a mail or Nextcloud server itself go to that project.

## Supported versions

Only the latest release gets security fixes. Brevduva updates itself, so staying current is automatic unless you turned
updates off.
