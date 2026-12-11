# Brevduva for NixOS and Nix: the release's AppImage, run in the environment it was built for (appimageTools), with its
# menu entry and icons. nix/source.json names the release (scripts/nix-source.mjs). The app doesn't update itself
# here: Nix does (updater.rs).
{ lib, appimageTools, fetchurl }:
let
  source = lib.importJSON ./source.json;
  pname = "brevduva";
  inherit (source) version;
  src = fetchurl { inherit (source) url hash; };
  contents = appimageTools.extract { inherit pname version src; };
in
appimageTools.wrapType2 {
  inherit pname version src;
  # secret-tool: the key that encrypts the account passwords is kept in the keyring, as on other systems
  extraPkgs = pkgs: [ pkgs.libsecret ];
  extraInstallCommands = ''
    for f in ${contents}/*.desktop; do
      install -Dm444 "$f" $out/share/applications/brevduva.desktop
    done
    substituteInPlace $out/share/applications/brevduva.desktop --replace-quiet 'Exec=AppRun' 'Exec=brevduva'
    if [ -d ${contents}/usr/share/icons ]; then cp -r ${contents}/usr/share/icons $out/share/; fi
  '';
  meta = {
    description = "A desktop mail app for Nextcloud";
    homepage = "https://github.com/martindahlswe/brevduva";
    license = lib.licenses.asl20;
    mainProgram = "brevduva";
    platforms = [ "x86_64-linux" ];
    sourceProvenance = [ lib.sourceTypes.binaryNativeCode ];
  };
}
