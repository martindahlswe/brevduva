# Release types

Brevduva's versions are **MAJOR.MINOR.PATCH**. Which number goes up depends on what changes for the person using
the app.

## Patch (1.4.0 → 1.4.1): the same app, working better

- Bug fixes, crash fixes and security fixes.
- Translations and wording fixes.
- Small polish to something that already exists, such as spacing, alignment, or an option that ignored a setting.
- Performance or network-traffic fixes that change nothing you can see.

A patch release has **no** database migrations, new settings or new features. It doesn't remove or change anything
people rely on.

You can always go back to the previous patch of the same minor version. Patch releases can ship at any time, as
often as needed.

## Minor (1.4.x → 1.5.0): new things, nothing taken away

- New features, settings, menus or views.
- Support for a new protocol, provider or platform.
- Visible changes to how something works, such as a new default or a redesigned screen.
- Additive database migrations, such as new tables or columns. The CHANGELOG says so, and says whether going back to
  the previous minor version still works.
- New or updated bundled AI models.

Features gather on `main` and are released together once they are ready and tested.

## Major (1.x → 2.0.0): something people relied on changes or goes away

- Removing a feature, a platform, an operating system version or a package format.
- Data changes that can't be undone, where older versions can no longer open the data folder.
- Changes to how updates are delivered or signed, or to where data is stored.
- Ending support for a kind of server or account.

Major releases are rare and announced in advance. Their CHANGELOG entry includes a migration note.

## Choosing the version

The CHANGELOG decides it:

- Any entry under **Added**, or any database migration, makes it a **minor** release.
- Only **Fixed** (and **Security**) entries make it a **patch** release.
- Anything in the major list above makes it a **major** release.

A security fix ships right away as a patch on the newest minor version. It doesn't wait for a feature release.

When a fix is ready but unreleased features are already on `main`, either wait for the next minor release, or make
the patch from the last release tag.
