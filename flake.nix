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
      candidate = import ./nix/activation-candidate.nix { inherit pkgs; };
      environment = import ./nix/environment.nix;
      preview = import ./nix/preview.nix { inherit (nixpkgs) lib; };
    in
    {
      nixosModules.default = module;
      lib = { inherit preview candidate environment; };
      packages.${system} = {
        default = package;
        pikanix = package;
        # Opt in explicitly. Ordinary flake checks must not boot a guest.
        activation-test = pkgs.testers.runNixOSTest (
          import ./nix/activation-test.nix { inherit module candidate; }
        );
        boot-test = pkgs.testers.runNixOSTest (
          import ./nix/boot-test.nix { inherit module candidate pkgs; }
        );
        environment-test = pkgs.testers.runNixOSTest (
          import ./nix/environment-test.nix { inherit module pkgs; }
        );
        vm-test = pkgs.testers.runNixOSTest (import ./nix/vm-test.nix { inherit module; });
      };
      checks.${system} = import ./nix/checks.nix {
        source = self;
        inherit
          pkgs
          package
          module
          environment
          preview
          nixpkgs
          system
          ;
      };
      formatter.${system} = pkgs.nixfmt;
    };
}
