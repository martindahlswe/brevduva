{
  description = "Brevduva, a desktop mail app for Nextcloud";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAll (pkgs: rec {
        brevduva = pkgs.callPackage ./nix/package.nix { };
        default = brevduva;
      });
      overlays.default = final: _prev: { brevduva = final.callPackage ./nix/package.nix { }; };
    };
}
