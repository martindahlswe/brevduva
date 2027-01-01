// The Linux packages by processor, and what a release calls them (stage.mjs makes them; the Release workflow's lists in
// .github/workflows/release.yml are held to these by scripts/test/linuxPackages.test.ts).
// 64-bit ARM has a .deb only: it is for phones and boards on Debian (Plasma Mobile), and nothing asks for an .rpm yet.

/** Tauri's bundles for a Linux target (a Rust triple, or its first part): "deb,rpm", or what --bundles asked for. */
export function linuxBundles(target, asked) {
  return asked ?? (target.split("-")[0] === "aarch64" ? "deb" : "deb,rpm");
}

/**
 * The release's file for each bundle, and its key in latest.json as the updater plugin looks it up. Never a bare
 * linux-<arch> key: an AppImage of 1.3.4 or earlier falls back to it and would write the package over itself (updater.rs).
 */
export function linuxReleaseFiles(version, arch, bundles) {
  // a .deb has Debian's name for the processor, an .rpm the kernel's
  const debArch = { x86_64: "amd64", aarch64: "arm64" }[arch] ?? arch;
  return bundles.split(",").map((b) => ({
    bundle: b,
    name: `Brevduva-${version}-${b === "deb" ? debArch : arch}.${b}`,
    key: `linux-${arch}-${b}`,
  }));
}
