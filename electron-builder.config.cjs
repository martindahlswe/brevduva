// electron-builder's configuration. Run with --projectDir stage (see package.json): the app is fully bundled, so
// electron-builder must not look for node_modules in the repository root, where it would pick up the PostgreSQL package a
// second time. Paths here are relative to stage/.
//
// macOS signing: with BREVDUVA_MAC_SIGN=1 the app is signed with a Developer ID (the certificate in CSC_LINK, with
// CSC_KEY_PASSWORD) under the hardened runtime, and notarized by Apple with an App Store Connect API key (APPLE_API_KEY, the
// path to the .p8 file; APPLE_API_KEY_ID; APPLE_API_ISSUER), so macOS opens it without a warning. Without it the bundle is
// signed ad hoc: consistently, but by no developer, so macOS asks the first time it is opened. The release workflow sets
// these from the repository's secrets (see CONTRIBUTING.md).
const sign = process.env.BREVDUVA_MAC_SIGN === "1";
if (sign) {
  const missing = ["CSC_LINK", "CSC_KEY_PASSWORD", "APPLE_API_KEY", "APPLE_API_KEY_ID", "APPLE_API_ISSUER"].filter((k) => !process.env[k]);
  if (missing.length) throw new Error(`BREVDUVA_MAC_SIGN=1 needs ${missing.join(", ")}`);
}

/** @type {import("electron-builder").Configuration} */
module.exports = {
  appId: "io.github.martindahlswe.brevduva",
  productName: "Brevduva",
  copyright: "Copyright © Martin Dahl",
  directories: { app: ".", output: "../release", buildResources: "../build" },
  electronVersion: "45.5.0",
  asar: true,
  electronLanguages: ["en", "en_GB"], // the interface is English only
  files: [
    "dist/**/*",
    "package.json",
    // everything is bundled into dist/; the repository's node_modules (above stage/) must not be packed in
    "!**/node_modules/**",
  ],
  extraResources: [
    { from: "../resources/web", to: "web" },
    { from: "../resources/service", to: "service" },
    { from: "../resources/postgres", to: "postgres" },
  ],
  // Fixed file names: the app's updater (src/update.ts) finds its package in a release by them.
  artifactName: "${productName}-${version}-${arch}.${ext}",
  protocols: [{ name: "Email", schemes: ["mailto"] }],
  mac: {
    category: "public.app-category.productivity",
    target: [{ target: "dmg" }, { target: "zip" }],
    icon: "../build/icon.png",
    artifactName: "${productName}-${version}-${arch}-mac.${ext}",
    extendInfo: { NSUserNotificationAlertStyle: "banner" },
    ...(sign
      ? {
          // the Developer ID certificate in CSC_LINK; notarizing needs the hardened runtime
          hardenedRuntime: true,
          entitlements: "../build/entitlements.mac.plist",
          entitlementsInherit: "../build/entitlements.mac.plist",
          notarize: true,
        }
      : {
          identity: "-", // ad hoc
          hardenedRuntime: false, // only for a real signature, which also needs notarizing
        }),
  },
  linux: {
    category: "Network;Email",
    target: ["AppImage", "deb"],
    icon: "../build/icon.png",
    mimeTypes: ["x-scheme-handler/mailto"],
    // the .deb needs a maintainer with an address (GitHub's no-reply form: issues go to the repository)
    maintainer: "Martin Dahl <martindahlswe@users.noreply.github.com>",
    synopsis: "Mail, calendar and contacts for Nextcloud and any IMAP server",
  },
  win: {
    target: "nsis",
    artifactName: "${productName}-${version}-${arch}-setup.${ext}",
    icon: "../build/icon.png",
  },
};
