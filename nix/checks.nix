{
  pkgs,
  source,
  package,
  module,
  environment,
  preview,
  nixpkgs,
  system,
}:
let
  evaluateWith =
    platform: settings: extra:
    (nixpkgs.lib.nixosSystem {
      modules = [
        platform
        module
        {
          system.stateVersion = "26.11";
          services.pikanix = settings;
        }
        extra
      ];
    }).config;
  # The policy cases vary module settings, never the package set.
  evaluate = evaluateWith {
    imports = [ nixpkgs.nixosModules.readOnlyPkgs ];
    nixpkgs.pkgs = pkgs;
  };
  off = evaluate { } { };
  empty = evaluate { enable = true; } { };
  allEmpty = evaluate {
    enable = true;
    programOriginReaders = [ ];
    originPrograms = [ ];
    tryJqUsers = [ ];
    tryRipgrepUsers = [ ];
    tryYqGoUsers = [ ];
  } { };
  yqOnly = evaluate {
    enable = true;
    tryYqGoUsers = [ 1000 ];
  } { };
  trials = evaluate {
    enable = true;
    tryJqUsers = [ 1000 ];
    tryRipgrepUsers = [ 1000 ];
    tryYqGoUsers = [ 1000 ];
  } { };
  yqInvalid = evaluate {
    enable = true;
    tryYqGoUsers = [ 0 ];
  } { };
  yqTooLarge = evaluate {
    enable = true;
    tryYqGoUsers = [ 4294967295 ];
  } { };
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
  bootSettings = activation // {
    bootOwners = [ 1000 ];
  };
  bootSystem =
    settings: extra:
    evaluate settings {
      boot.loader.systemd-boot = {
        enable = true;
      }
      // extra;
      boot.loader.grub.enable = false;
    };
  boot = bootSystem bootSettings { };
  unsafeBuild = evaluate settings { nix.settings.sandbox = false; };
  critical =
    users: units:
    evaluate {
      enable = true;
      criticalServiceReaders = users;
      criticalServices = units;
    } { };
  monitored = critical [ 1000 101 ] [ "worker@daily.service" "a.service" ];
  origin =
    users: programs:
    evaluate {
      enable = true;
      programOriginReaders = users;
      originPrograms = programs;
    } { };
  originOnly = origin [ 1000 101 ] [ "rg" "c++" ];
  longestName = pkgs.lib.concatStrings (pkgs.lib.replicate 255 "x");
  eightPrograms = [ "rg" "c++" "a-b" "v1.0" "_A9" "_" "1" longestName ];
  diagnostics = evaluate {
    enable = true;
    generationReaders = [ 1101 ];
    serviceReaders = [ 1102 ];
    spaceReaders = [ 1103 ];
    tryJqUsers = [ 1105 ];
    tryRipgrepUsers = [ 1106 ];
    tryYqGoUsers = [ 1107 ];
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
  trialPackageInstalled =
    cfg:
    builtins.any (
      package:
      builtins.isAttrs package
      && builtins.elem (package.pname or package.name or "") [
        "jq"
        "ripgrep"
        "yq-go"
      ]
    ) cfg.environment.systemPackages;
  policy = cfg: cfg.environment.etc."pikanix/policy.json".source;
  probe = pkgs.callPackage ./probe.nix { };
in
{
  inherit package;
  documentation = pkgs.runCommand "pikanix-documentation-check" { } ''
    ${pkgs.python3}/bin/python3 ${source}/tools/check_docs.py ${package}/bin/pikanix
    touch "$out"
  '';
  environment = import ./environment-check.nix { inherit pkgs environment; };
  preview = import ./preview-check.nix {
    inherit
      pkgs
      package
      preview
      ;
    # Preview complete systems with NixOS's own package defaults.
    evaluate = evaluateWith { nixpkgs.hostPlatform = system; };
  };
  probe = pkgs.runCommand "pikanix-probe-check" { } ''
    printf 'PikaNix build probe v1\n' | cmp - ${probe}
    touch "$out"
  '';
  module =
    assert !(off.environment.etc ? "pikanix/activation.json");
    assert !(empty.environment.etc ? "pikanix/activation.json");
    assert !(active.environment.etc ? "pikanix/activation.json");
    assert !(activated.environment.etc ? "pikanix/boot.json");
    assert !(off.environment.etc ? "pikanix/boot.json");
    assert !(rejects boot);
    assert !(boot.systemd.user.services ? pikanix-executor);
    assert boot.nix.settings.trusted-users == off.nix.settings.trusted-users;
    assert rejects (evaluate bootSettings { });
    assert rejects (bootSystem (bootSettings // { bootOwners = [ 1001 ]; }) { });
    assert rejects (bootSystem bootSettings { bootCounting.enable = true; });
    assert rejects (bootSystem bootSettings { configurationLimit = 1; });
    assert rejects (bootSystem bootSettings { extraFiles."loader/loader.conf" = ./checks.nix; });
    assert rejects (bootSystem bootSettings { installDeviceTree = true; });
    assert rejects (
      evaluate bootSettings {
        boot.loader.systemd-boot.enable = true;
        boot.loader.grub.enable = false;
        system.boot.extraInitrd.paths = [ "other.img" ];
      }
    );
    assert rejects (
      evaluate bootSettings {
        boot.loader.systemd-boot.enable = true;
        boot.loader.grub.enable = false;
        boot.kernelParams = [ "acpi_osi=\"Windows 2020\"" ];
      }
    );
    assert rejects (
      evaluate bootSettings {
        boot.loader.systemd-boot.enable = true;
        boot.loader.grub.enable = false;
        boot.kernelParams = [ "rdinit=/other" ];
      }
    );
    assert rejects (
      evaluate bootSettings {
        boot.loader.systemd-boot.enable = true;
        boot.loader.grub.enable = false;
        system.switch.enable = false;
      }
    );
    assert !(rejects activated);
    assert !(activated.systemd.user.services ? pikanix-executor);
    assert activated.nix.settings.trusted-users == off.nix.settings.trusted-users;
    assert builtins.elem "d /var/lib/pikanix-activation 0700 root root -"
      activated.systemd.tmpfiles.rules;
    assert rejects (evaluate activation { nix.settings.sandbox-fallback = pkgs.lib.mkForce true; });
    assert !(off.environment.etc ? "pikanix/policy.json");
    assert !(off.systemd.user.services ? pikanix-executor);
    assert !(empty.systemd.user.services ? pikanix-executor);
    assert !empty.services.pikanix.declarations.enable;
    assert empty.services.pikanix.declarations.lockSha256 == null;
    assert rejects (
      evaluate {
        enable = true;
        declarations.lockSha256 = builtins.hashString "sha256" "unpublished";
      } { }
    );
    assert active.systemd.user.services.pikanix-executor.unitConfig.ConditionUser == [ "|1000" ];
    assert active.systemd.user.services.pikanix-executor.serviceConfig.NoNewPrivileges;
    assert active.nix.settings.trusted-users == off.nix.settings.trusted-users;
    assert !(rejects active);
    assert rejects unsafeBuild;
    assert !(rejects monitored);
    assert !(rejects allEmpty);
    assert !(rejects yqOnly);
    assert !(rejects trials);
    assert "${policy allEmpty}" == "${policy empty}";
    assert !(trialPackageInstalled empty);
    assert !(trialPackageInstalled yqOnly);
    assert !(trialPackageInstalled trials);
    assert
      yqOnly.systemd.user.services.pikanix-executor.unitConfig.ConditionUser == [
        "|1000"
      ];
    assert
      trials.systemd.user.services.pikanix-executor.unitConfig.ConditionUser == [
        "|1000"
      ];
    assert yqOnly.systemd.user.services.pikanix-executor.serviceConfig.PrivateNetwork;
    assert trials.systemd.user.services.pikanix-executor.serviceConfig.PrivateNetwork;
    assert
      yqOnly.systemd.user.services.pikanix-executor.serviceConfig.RestrictAddressFamilies == [
        "AF_UNIX"
        "AF_NETLINK"
      ];
    assert
      trials.systemd.user.services.pikanix-executor.serviceConfig.RestrictAddressFamilies == [
        "AF_UNIX"
        "AF_NETLINK"
      ];
    assert !(builtins.tryEval (builtins.stringLength "${policy yqInvalid}")).success;
    assert !(builtins.tryEval (builtins.stringLength "${policy yqTooLarge}")).success;
    assert
      monitored.systemd.user.services.pikanix-executor.unitConfig.ConditionUser == [
        "|101"
        "|1000"
      ];
    assert rejects (critical [ ] [ "a.service" ]);
    assert rejects (critical [ 1000 ] [ ]);
    assert rejects (critical [ 1000 1000 ] [ "a.service" ]);
    assert rejects (critical [ 1000 ] [ "a.service" "a.service" ]);
    assert rejects (critical [ 1000 ] [ "a*.service" ]);
    assert rejects (critical [ 1000 ] [ "a@.service" ]);
    assert rejects (critical [ 1000 ] [ "--system.service" ]);
    assert rejects (critical [ 1000 ] [ "a.timer" ]);
    assert !(rejects (critical [ 1000 ] (builtins.genList (i: "app${toString i}.service") 8)));
    assert rejects (critical [ 1000 ] (builtins.genList (i: "app${toString i}.service") 9));
    assert !(rejects originOnly);
    assert !originOnly.services.pikanix.declarations.enable;
    assert
      originOnly.systemd.user.services.pikanix-executor.unitConfig.ConditionUser == [
        "|101"
        "|1000"
      ];
    assert rejects (origin [ ] [ "rg" ]);
    assert rejects (origin [ 1000 ] [ ]);
    assert rejects (origin [ 1000 1000 ] [ "rg" ]);
    assert rejects (origin [ 1000 ] [ "rg" "rg" ]);
    assert !(rejects (origin [ 1000 ] eightPrograms));
    assert rejects (origin [ 1000 ] (eightPrograms ++ [ "extra" ]));
    assert builtins.all (name: rejects (origin [ 1000 ] [ name ])) [
      ""
      ".rg"
      "--help"
      "bin/rg"
      "r*"
      "rg -V"
      "字"
      "${longestName}x"
    ];
    assert builtins.all (
      uid: !(builtins.tryEval (builtins.stringLength "${policy (origin [ uid ] [ "rg" ])}")).success
    ) [
      0
      4294967295
    ];
    assert !(rejects diagnostics);
    assert
      diagnostics.systemd.user.services.pikanix-executor.unitConfig.ConditionUser == [
        "|1101"
        "|1102"
        "|1103"
        "|1104"
        "|1105"
        "|1106"
        "|1107"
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
      cmp ${policy empty} ${policy boot}
      cmp ${policy allEmpty} ${policy empty}
      grep -Fx '{"owners":[1000],"schema":1,"ttl":60,"version":"1"}' ${
        boot.environment.etc."pikanix/boot.json".source
      }
      grep -F '"buildProbe":null' ${policy empty}
      grep -F '"currentSystem":{"users":[],"version":"1"}' ${policy empty}
      grep -F '"currentSystem":{"users":[1000],"version":"1"}' ${policy active}
      grep -F 'pikanix-probe-v1.drv' ${policy active}
      if grep -E 'generationReaders|serviceReaders|criticalServices|programOrigin|spaceReaders|restartUserService|tryJq|tryRipgrep|tryYqGo' ${policy empty} ${policy active}; then
        exit 1
      fi
      grep -Fx '{"buildProbe":null,"criticalServices":{"units":["a.service","worker@daily.service"],"users":[101,1000],"version":"1"},"currentSystem":{"users":[],"version":"1"},"schema":1,"ttl":60}' ${policy monitored}
      grep -Fx '{"buildProbe":null,"currentSystem":{"users":[],"version":"1"},"programOrigin":{"programs":["c++","rg"],"users":[101,1000],"version":"1"},"schema":1,"ttl":60}' ${policy originOnly}
      grep -F '"currentSystem":{"users":[],"version":"1"}' ${policy diagnostics}
      grep -F '"output":"${pkgs.lib.getBin pkgs.jq}"' ${policy diagnostics}
      grep -F '"output":"${pkgs.lib.getBin pkgs.ripgrep}"' ${policy diagnostics}
      grep -F '"output":"${pkgs.lib.getBin pkgs.yq-go}"' ${policy diagnostics}
      grep -F '"generationReaders":{"users":[1101],"version":"1"}' ${policy diagnostics}
      grep -F '"serviceReaders":{"users":[1102],"version":"1"}' ${policy diagnostics}
      grep -F '"spaceReaders":{"users":[1103],"version":"1"}' ${policy diagnostics}
      grep -F '"restartUserService":{"unit":"backup@daily.service","users":[1104],"version":"1"}' ${policy diagnostics}
      grep -F '"tryYqGo":{"closure":' ${policy yqOnly}
      grep -F '"output":"${pkgs.lib.getBin pkgs.yq-go}"' ${policy yqOnly}
      if grep -E 'tryJq|tryRipgrep' ${policy yqOnly}; then
        exit 1
      fi
      grep -F '"tryJq":' ${policy trials}
      grep -F '"tryRipgrep":' ${policy trials}
      grep -F '"tryYqGo":' ${policy trials}
      grep -F '"output":"${pkgs.lib.getBin pkgs.jq}"' ${policy trials}
      grep -F '"output":"${pkgs.lib.getBin pkgs.ripgrep}"' ${policy trials}
      grep -F '"output":"${pkgs.lib.getBin pkgs.yq-go}"' ${policy trials}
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
    pikanix status | grep -F 'No saved checks'
    pikanix plan history | grep -F 'No saved checks'
    pikanix task list
    pikanix session list
    pikanix policy list | grep -Fx 'Default: ask'
    pikanix workflow list
    test ! -e "$XDG_STATE_HOME"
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
