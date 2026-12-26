{ lib }:
config:
let
  # Keep output paths as data. Writing the JSON to a file must not pull the
  # entire system closure into a build or give it any authority to activate.
  path = drv: builtins.unsafeDiscardStringContext drv.outPath;
  names = lib.lists.uniqueStrings;
  loader = config.boot.loader;
  # Match the declared system units selected by the NixOS systemd module.
  # Vendor units, runtime state and user services are outside this view.
  units = removeAttrs config.systemd.units config.systemd.suppressedSystemUnits;
  services = lib.filterAttrs (name: unit: lib.hasSuffix ".service" name && unit.enable) units;
in
{
  schema = 1;
  system = path config.system.build.toplevel;
  packages = names (map path config.environment.systemPackages);
  services = lib.mapAttrs (_: service: {
    unit = path service.unit;
    wantedBy = names service.wantedBy;
    requiredBy = names service.requiredBy;
  }) services;
  boot = {
    kernel = path config.system.build.kernel;
    initrd = if config.boot.initrd.enable then path config.system.build.initialRamdisk else null;
    loader =
      if loader.systemd-boot.enable then
        "systemd-boot"
      else if loader.grub.enable then
        "grub"
      else
        "other";
  };
}
