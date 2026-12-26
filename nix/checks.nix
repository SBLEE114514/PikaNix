{
  pkgs,
  package,
  module,
  environment,
  preview,
  nixpkgs,
  system,
}:
let
  evaluate =
    settings: extra:
    (nixpkgs.lib.nixosSystem {
      inherit system;
      modules = [
        module
        {
          system.stateVersion = "26.11";
          services.pikanix = settings;
        }
        extra
      ];
    }).config;
  off = evaluate { } { };
  empty = evaluate { enable = true; } { };
  settings = {
    enable = true;
    readers = [ 1000 ];
    builders = [ 1000 ];
  };
  active = evaluate settings { };
  activation = {
    enable = true;
    activationOwners = [ 1000 ];
  };
  activated = evaluate activation { };
  unsafeBuild = evaluate settings { nix.settings.sandbox = false; };
  diagnostics = evaluate {
    enable = true;
    generationReaders = [ 1101 ];
    serviceReaders = [ 1102 ];
    spaceReaders = [ 1103 ];
    tryJqUsers = [ 1105 ];
    tryRipgrepUsers = [ 1106 ];
    restartUsers = [ 1104 ];
    restartUnit = "backup@daily.service";
  } { };
  restart =
    unit:
    evaluate {
      enable = true;
      restartUsers = [ 1104 ];
      restartUnit = unit;
    } { };
  rejects =
    cfg:
    builtins.any (a: !a.assertion && pkgs.lib.hasPrefix "services.pikanix" a.message) cfg.assertions;
  policy = cfg: cfg.environment.etc."pikanix/policy.json".source;
  probe = pkgs.callPackage ./probe.nix { };
in
{
  inherit package;
  environment = import ./environment-check.nix { inherit pkgs environment; };
  preview = import ./preview-check.nix {
    inherit
      pkgs
      package
      evaluate
      preview
      ;
  };
  probe = pkgs.runCommand "pikanix-probe-check" { } ''
    printf 'PikaNix build probe v1\n' | cmp - ${probe}
    touch "$out"
  '';
  module =
    assert !(off.environment.etc ? "pikanix/activation.json");
    assert !(empty.environment.etc ? "pikanix/activation.json");
    assert !(active.environment.etc ? "pikanix/activation.json");
    assert !(rejects activated);
    assert !(activated.systemd.user.services ? pikanix-executor);
    assert activated.nix.settings.trusted-users == off.nix.settings.trusted-users;
    assert builtins.elem "d /var/lib/pikanix-activation 0700 root root -"
      activated.systemd.tmpfiles.rules;
    assert rejects (evaluate activation { nix.settings.sandbox-fallback = pkgs.lib.mkForce true; });
    assert !(off.environment.etc ? "pikanix/policy.json");
    assert !(off.systemd.user.services ? pikanix-executor);
    assert !(empty.systemd.user.services ? pikanix-executor);
    assert active.systemd.user.services.pikanix-executor.unitConfig.ConditionUser == [ "|1000" ];
    assert active.systemd.user.services.pikanix-executor.serviceConfig.NoNewPrivileges;
    assert active.nix.settings.trusted-users == off.nix.settings.trusted-users;
    assert !(rejects active);
    assert rejects unsafeBuild;
    assert !(rejects diagnostics);
    assert
      diagnostics.systemd.user.services.pikanix-executor.unitConfig.ConditionUser == [
        "|1101"
        "|1102"
        "|1103"
        "|1104"
        "|1105"
        "|1106"
      ];
    assert
      active.systemd.user.services.pikanix-executor.serviceConfig.RestrictAddressFamilies
      == [ "AF_UNIX" ];
    assert
      diagnostics.systemd.user.services.pikanix-executor.serviceConfig.RestrictAddressFamilies == [
        "AF_UNIX"
        "AF_NETLINK"
      ];
    assert diagnostics.systemd.user.services.pikanix-executor.serviceConfig.PrivateNetwork;
    assert rejects (restart null);
    assert rejects (restart "pikanix-executor.service");
    assert rejects (restart "--all.service");
    pkgs.runCommand "pikanix-module-check" { } ''
      grep -Fx '{"owners":[1000],"schema":1,"ttl":60,"version":"1"}' ${
        activated.environment.etc."pikanix/activation.json".source
      }
      cmp ${policy empty} ${policy activated}
      grep -F '"buildProbe":null' ${policy empty}
      grep -F '"currentSystem":{"users":[],"version":"1"}' ${policy empty}
      grep -F '"currentSystem":{"users":[1000],"version":"1"}' ${policy active}
      grep -F 'pikanix-probe-v1.drv' ${policy active}
      if grep -E 'generationReaders|serviceReaders|spaceReaders|restartUserService|tryJq|tryRipgrep' ${policy empty} ${policy active}; then
        exit 1
      fi
      grep -F '"currentSystem":{"users":[],"version":"1"}' ${policy diagnostics}
      grep -F '"output":"${pkgs.lib.getBin pkgs.jq}"' ${policy diagnostics}
      grep -F '"output":"${pkgs.lib.getBin pkgs.ripgrep}"' ${policy diagnostics}
      grep -F '"generationReaders":{"users":[1101],"version":"1"}' ${policy diagnostics}
      grep -F '"serviceReaders":{"users":[1102],"version":"1"}' ${policy diagnostics}
      grep -F '"spaceReaders":{"users":[1103],"version":"1"}' ${policy diagnostics}
      grep -F '"restartUserService":{"unit":"backup@daily.service","users":[1104],"version":"1"}' ${policy diagnostics}
      cp ${policy active} "$out"
    '';
  cli = pkgs.runCommand "pikanix-cli-check" { nativeBuildInputs = [ package ]; } ''
    export XDG_STATE_HOME="$TMPDIR/state" XDG_RUNTIME_DIR="$TMPDIR/run"
    mkdir -m 700 "$XDG_RUNTIME_DIR"
    test "$(pikanix agent list)" = "$(printf 'pika\tPika Agent\tdefault')"
    pikanix agent show pika | grep -Fx 'Permissions: none'
    # The unit-test planner must also be unreachable by direct lookup.
    if pikanix agent show stand-in; then
      exit 1
    fi
    pikanix capability list | grep -F 'nixos.current-system'
    id=$(pikanix task create --goal inspect --scope nixos:current-system \
      --constraint local --acceptance checked)
    pikanix policy explain "$id" nixos.current-system --version 1 | grep -Fx 'User decision: ask'
    pikanix policy set nixos.current-system --version 1 --decision allow
    pikanix policy explain "$id" nixos.current-system --version 1 | grep -Fx 'Authorization: blocked'
    if pikanix policy approve "$id" nixos.current-system --version 1 --handoff 0; then
      exit 1
    fi
    if pikanix capability run "$id" read nixos.current-system --version 1 --handoff 0; then
      exit 1
    fi
    pikanix task show "$id" | grep -F 'Status: Created'
    pikanix task revoke "$id" --after 0
    pikanix task resume "$id" --after 1
    pikanix task show "$id" | grep -F 'Handoff: 2'
    touch "$out"
  '';
}
