# Contributing

Thanks for helping. Brevduva is the desktop shell; the mail and calendar app it runs is
[NCMail](https://github.com/martindahlswe/ncmail), included as the `ncmail` git submodule. Changes to what you see in
the window (mail, calendar, settings, themes) and to the service belong in NCMail; changes to the window, menus,
packaging, notifications and anything else that only exists on the desktop belong here.

## Setting up

```bash
git clone --recurse-submodules https://github.com/martindahlswe/brevduva.git
cd brevduva
pnpm install
pnpm dev          # bundle and run, without rebuilding the web app
```

`pnpm start` also rebuilds NCMail's web app first. Development builds keep their data in `Brevduva (development)`,
apart from an installed Brevduva.

## Before opening a pull request

```bash
pnpm typecheck
pnpm test
pnpm build && pnpm test:app   # the app starts and checks for updates
pnpm test:ncmail  # NCMail's API tests (needs Docker), when the submodule changed
pnpm dist         # when packaging changed
```

Updating NCMail is a pull request that moves the submodule to a newer NCMail commit (`git -C ncmail checkout <commit>`
and commit the change). CI builds the packages for macOS, Linux and Windows from every pull request.

## Releasing

A Brevduva release follows an NCMail release: move the submodule to NCMail's release first.

1. Set the version (`node scripts/version.mjs 0.6.3`) and add a section to `CHANGELOG.md`; `pnpm version:check`
   checks both.
2. Tag the commit on main (`git tag v0.6.3 && git push origin v0.6.3`). The Release workflow builds the packages for
   each system and attaches them to a draft GitHub release, which a maintainer then publishes.
3. Publishing it is what installed copies see: they update to the latest published release (drafts and pre-releases
   are never offered). Keep the package names electron-builder.yml gives them, as the app looks for those.

By contributing you agree that your contributions are licensed under the Apache License 2.0, like the rest of the
project.
