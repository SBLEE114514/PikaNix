{
  pkgs,
  package,
  evaluate,
  preview,
}:
let
  # Evaluate real configurations. Only context-free JSON and the CLI enter
  # the check's build inputs, never a system closure or a service script.
  sample =
    changed:
    preview (
      evaluate { } {
        fileSystems."/" = {
          device = "/dev/vda";
          fsType = "ext4";
        };
        boot.loader = {
          grub = {
            enable = !changed;
            device = "nodev";
          };
          systemd-boot.enable = changed;
        };
        environment.systemPackages = pkgs.lib.optional changed pkgs.hello;
        systemd.services = {
          test-pika = {
            serviceConfig = {
              Type = "oneshot";
              ExecStart = if changed then "/bin/test-private-changed" else "/bin/test-private";
            };
            wantedBy = pkgs.lib.optional changed "multi-user.target";
            requiredBy = pkgs.lib.optional (!changed) "other.service";
          };
          masked.enable = false;
          suppressed.serviceConfig.ExecStart = "/bin/test-private";
        };
        systemd.suppressedSystemUnits = [ "suppressed.service" ];
      }
    );
  before = sample false;
  after = sample true;
  export =
    name: value:
    let
      json = builtins.toJSON value;
    in
    assert !(builtins.hasContext json);
    assert !(pkgs.lib.hasInfix "test-private" json);
    builtins.toFile name json;
in
assert before.system != after.system;
assert !(builtins.elem pkgs.hello.outPath before.packages);
assert builtins.elem pkgs.hello.outPath after.packages;
assert !(after.services ? "masked.service");
assert !(after.services ? "suppressed.service");
assert before.services."test-pika.service".unit != after.services."test-pika.service".unit;
assert before.services."test-pika.service".requiredBy == [ "other.service" ];
assert after.services."test-pika.service".wantedBy == [ "multi-user.target" ];
assert before.boot.loader == "grub";
assert after.boot.loader == "systemd-boot";
pkgs.runCommand "pikanix-preview-check" { nativeBuildInputs = [ package ]; } ''
  pikanix plan preview --config ${export "before.json" before} ${export "after.json" after} > "$out"
  grep -F 'test-pika.service' "$out"
  grep -F 'hello-' "$out"
  grep -F 'grub' "$out"
  grep -F 'systemd-boot' "$out"
''
