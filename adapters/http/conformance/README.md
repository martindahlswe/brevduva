# Conformance checks

`compare.mjs` holds the Rust service (`brevduva-service`) to the answers NCMail's service gave the same requests. It needs
the test stack (`pnpm test:up`, from `testing/`) and a debug build of the service (`cargo build -p brevduva-http`):

```bash
node adapters/http/conformance/compare.mjs
```

What is here:

- `recorded/answers.json`: NCMail's answers, in the order of the checks in `compare.mjs`. They were recorded on
  2026-12-14 by the last run with NCMail's service beside the Rust one (`compare.mjs --record`), with NCMail at commit
  `064ef0310f29c5145cc92b31181dbfaa5be3ac71` (0.11.3) as Brevduva 1.2.8 ran it. NCMail left the repository in 1.3, so
  `--record` no longer runs. Only the test stack's seeded test data is in them: test mailboxes `u..@example.test`,
  made-up people and messages.
- `recorded/test-only-keys-and-mail.json`: **test keys only**. Throwaway OpenPGP keys and S/MIME certificates (a test
  CA, made-up people at `example.test`) and the signed or encrypted messages of step 10, made by
  `secure-fixtures.mjs`. Nothing outside these checks reads them, and they protect nothing.
- `judge/`: NCMail's code for reading signed and encrypted mail (`apps/api/src/secure/` at the commit above), copied
  unchanged, so the checks read what the Rust service sends the way the recording read NCMail's. NCMail is
  Copyright Martin Dahl and the NCMail contributors, licensed under the Apache License, Version 2.0
  (https://www.apache.org/licenses/LICENSE-2.0). These files are used by the checks only and are not part of the app.
- `fake-nextcloud.mjs`: a Nextcloud of just the parts the checks use.
