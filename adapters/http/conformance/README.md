# End-to-end checks of the routes

`compare.mjs` runs the routes end to end: it starts the service (`brevduva-service`, the app's router on loopback behind
a token) against the test stack's real mail, calendar and contacts servers and a fake Nextcloud, and holds each answer
(status and JSON, ids numbered and times left out) to Brevduva's reference answer. It needs the test stack
(`pnpm test:up`, from `testing/`) and a debug build of the service (`cargo build -p brevduva-http`):

```bash
node adapters/http/conformance/compare.mjs
```

What is here:

- `recorded/answers.json`: Brevduva's reference answers, in the order of the checks in `compare.mjs`. They change only
  on purpose, in the same pull request as the API change that makes them differ. Only the test stack's seeded test data
  is in them: test mailboxes `u..@example.test`, made-up people and messages.
- `recorded/test-only-keys-and-mail.json`: **test keys only**. Throwaway OpenPGP keys and S/MIME certificates (a test
  CA, made-up people at `example.test`) and the signed or encrypted messages of step 10, made by
  `secure-fixtures.mjs`. Nothing outside these checks reads them, and they protect nothing.
- `judge/`: opens the signed and encrypted mail the service sends in step 10 (with every party's test keys), so the
  checks compare what a reader would see; `secure-fixtures.mjs` builds that step's mail with it. It is kept apart from
  Brevduva's own Rust code on purpose. Taken unchanged from NCMail 0.11.3 (`apps/api/src/secure/`, commit
  `064ef0310f29c5145cc92b31181dbfaa5be3ac71`), Copyright Martin Dahl and the NCMail contributors, licensed under the
  Apache License, Version 2.0 (https://www.apache.org/licenses/LICENSE-2.0). Used by the checks only, not part of the
  app.
- `fake-nextcloud.mjs`: a Nextcloud of just the parts the checks use.

## Updating the reference answers

There is no recording mode: the answers are edited by hand, one check at a time.

1. Run `compare.mjs`. A check that differs prints `DIFFERENT  <label>` with a `reference:` line and a `Brevduva:` line.
2. If Brevduva's answer is the one you want, find the entry with that `label` in `recorded/answers.json` and put the JSON
   from the `Brevduva:` line in its `answer`. It is already in the kept form (ids as `(id 1)`, `(n 2)`, UIDs as
   `(uid 1)`, times left out), so it can go in as it is.
3. A new check needs a new entry at its place in the order: `label` as `compare.mjs` prints it, `answer`, and `ids`
   (how many ids have been numbered by then; `compare.mjs` says where the numbering drifts). A removed check takes its
   entry out.
4. Run `compare.mjs` again until it says all answers are the same.

The first answers were recorded from NCMail 0.11.3, the service Brevduva replaced, which is why some differences are
still marked `known` in `compare.mjs` and some newer fields are left out of Brevduva's side (`NEWER_FIELDS`). A `known`
note can go once its answer is updated as above; a field in `NEWER_FIELDS` once every answer that has it is.
