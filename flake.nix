{
  description = "PikaNix task tracking and constrained NixOS capabilities";

  inputs.nixpkgs.url = "https://releases.nixos.org/nixos/26.11/nixos-26.11.2936.d33083e70a19/nixexprs.tar.xz";

  outputs =
    { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      package = pkgs.callPackage ./nix/package.nix { };
      module = import ./nix/module.nix;
      preview = import ./nix/preview.nix { inherit (nixpkgs) lib; };
    in
    {
      nixosModules.default = module;
      lib.preview = preview;
      packages.${system} = {
        default = package;
        pikanix = package;
        # Opt in explicitly. Ordinary flake checks must not boot a guest.
        vm-test = pkgs.testers.runNixOSTest (import ./nix/vm-test.nix { inherit module; });
      };
      checks.${system} = import ./nix/checks.nix {
        inherit
          pkgs
          package
          module
          preview
          nixpkgs
          system
          ;
      };
      formatter.${system} = pkgs.nixfmt;
    };
}
