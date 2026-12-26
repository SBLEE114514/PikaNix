{ module, candidate }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  system = config.specialisation.pika.configuration.system.build.toplevel;
  descriptor = candidate system;
  # The VM exporter follows outputs of .drv inputs. Import just the real
  # specialisation via the parent system's runtime closure. Let the guest
  # instantiate a small sandboxed derivation that relocates its self
  # references, so the candidate must actually be built before testing.
  relocate = ''
    export PATH="$coreutils/bin:$gnused/bin"
    cp -a "$source" "$out"
    chmod -R u+w "$out"
    for file in activate dry-activate prepare-root boot.json bin/switch-to-configuration; do
      if [ -f "$out/$file" ] && [ ! -L "$out/$file" ]; then
        sed -i "s|$source|$out|g" "$out/$file"
      fi
    done
  '';
  recipe =
    assert
      builtins.fromJSON (builtins.unsafeDiscardStringContext descriptor.text) == {
        schema = 1;
        derivation = system.drvPath;
        output = system.outPath;
      };
    assert
      builtins.getContext descriptor.text == {
        ${builtins.unsafeDiscardStringContext system.drvPath}.path = true;
      };
    pkgs.writeText "guest-candidate.nix" ''
      let
        # A stock guest has Nix without a checkout of nixpkgs.
        describe = import ${./activation-candidate.nix} { pkgs.writeText = builtins.toFile; };
      in describe (builtins.derivation {
        name = "nixos-system-pikanix-trial";
        system = builtins.currentSystem;
        source = builtins.storePath "${system}";
        coreutils = builtins.storePath "${pkgs.coreutils}";
        gnused = builtins.storePath "${pkgs.gnused}";
        builder = "/bin/sh";
        args = [ "-eu" "-c" ${builtins.toJSON relocate} ];
        allowSubstitutes = false;
        preferLocalBuild = true;
      })
    '';
in
{
  imports = [ module ];
  virtualisation.writableStore = true;
  environment.systemPackages = [ pkgs.util-linux ];
  virtualisation.writableStoreUseTmpfs = false;
  nix.settings = {
    sandbox = true;
    sandbox-fallback = false;
  };
  services.pikanix = {
    enable = true;
    activationOwners = [ 1000 ];
    generationReaders = [ 1000 ];
    serviceReaders = [ 1000 ];
    ttlSeconds = 120;
  };
  users.users.alice = {
    uid = 1000;
    isNormalUser = true;
    linger = true;
  };
  environment.etc."guest-candidate.nix" = lib.mkIf (!config.isSpecialisation) {
    source = recipe;
  };
  specialisation.pika.configuration = {
    environment.etc."pikanix-trial".text = "active";
    system.activationScripts.pikanix-interruption.text = ''
      if test -f /run/hold-trial; then
        echo 1 >> /run/trial-effects
        touch /run/in-trial
        while ! test -f /run/release-trial; do sleep 1; done
      fi
    '';
  };
}
