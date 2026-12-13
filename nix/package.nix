# Brevduva for NixOS and Nix: the release's .deb, its programs linked against NixOS's own WebKitGTK and GTK
# (autoPatchelfHook, wrapGAppsHook3) rather than run in an AppImage's environment, so icons, fonts and the system's
# look work as in other GTK apps. nix/source.json names the release (scripts/nix-source.mjs). The app doesn't update
# itself here: Nix does (updater.rs).
{
  lib, stdenv, fetchurl, dpkg, autoPatchelfHook, wrapGAppsHook3,
  webkitgtk_4_1, gtk3, glib, glib-networking, libsoup_3, openssl, librsvg, gdk-pixbuf, cairo, pango,
  libayatana-appindicator, libsecret, zlib, icu, libxml2, xz, lz4, zstd, readline,
}:
let
  source = lib.importJSON ./source.json;
in
stdenv.mkDerivation {
  pname = "brevduva";
  inherit (source) version;
  src = fetchurl { inherit (source) url hash; };

  nativeBuildInputs = [ dpkg autoPatchelfHook wrapGAppsHook3 ];
  buildInputs = [
    webkitgtk_4_1 gtk3 glib glib-networking libsoup_3 openssl librsvg gdk-pixbuf cairo pango
    (lib.getLib stdenv.cc.cc) zlib icu libxml2 xz lz4 zstd readline
  ];
  # the tray icon's library is opened while the app runs
  runtimeDependencies = [ libayatana-appindicator ];

  unpackPhase = "dpkg-deb -x $src .";
  installPhase = ''
    runHook preInstall
    mkdir -p $out
    cp -r usr/bin usr/lib usr/share $out/
    runHook postInstall
  '';
  # Tauri finds its resources at bin/../lib/Brevduva; secret-tool keeps the key for the account passwords
  preFixup = ''
    addAutoPatchelfSearchPath $out/lib/Brevduva/postgres/lib
    gappsWrapperArgs+=(--prefix PATH : ${lib.makeBinPath [ libsecret ]})
  '';

  meta = {
    description = "A desktop mail app for Nextcloud";
    homepage = "https://github.com/martindahlswe/brevduva";
    # Brevduva is Apache-2.0 (three files MPL-2.0); the .deb also carries third-party code under its own licenses,
    # listed with their texts in lib/Brevduva/web/THIRD-PARTY-NOTICES.txt (PostgreSQL's libraries include LGPL ones)
    license = with lib.licenses; [ asl20 mpl20 mit bsd3 postgresql lgpl21Plus ];
    mainProgram = "brevduva";
    platforms = [ "x86_64-linux" ];
    sourceProvenance = [ lib.sourceTypes.binaryNativeCode ];
  };
}
