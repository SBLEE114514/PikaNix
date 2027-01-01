{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.pikanix;
  # Omit the top-level path. Embedding it here would refer back to this
  # same system. The reader takes it from the directory it opened.
  snapshotJSON =
    let
      projection = (import ./preview.nix { inherit lib; }) config;
      revision = config.system.configurationRevision;
      json = builtins.toJSON {
        schema = 1;
        inherit (projection) packages services boot;
        configurationRevision =
          if revision != null && builtins.match "([0-9a-f]{40}|[0-9a-f]{64})" revision != null then
            revision
          else
            null;
        inherit (cfg.declarations) lockSha256;
      };
    in
    assert !builtins.hasContext json;
    assert builtins.stringLength json <= 32 * 1024 * 1024;
    json;
  snapshot = pkgs.writeText "pikanix-declarations.json" snapshotJSON;
  uidList =
    description:
    lib.mkOption {
      type = lib.types.listOf (lib.types.ints.between 1 4294967294);
      default = [ ];
      inherit description;
    };
  criticalReaders = builtins.sort builtins.lessThan cfg.criticalServiceReaders;
  criticalUnits = builtins.sort builtins.lessThan cfg.criticalServices;
  validService =
    unit:
    builtins.stringLength unit <= 255
    && builtins.match "[A-Za-z0-9_][A-Za-z0-9_.:-]*(@[A-Za-z0-9_.:-]+)?[.]service" unit != null;
  originReaders = builtins.sort builtins.lessThan cfg.programOriginReaders;
  originPrograms = builtins.sort builtins.lessThan cfg.originPrograms;
  validProgram =
    name:
    builtins.stringLength name <= 255
    && builtins.match "[A-Za-z0-9_][A-Za-z0-9_+.-]*" name != null;
  users = lib.unique (
    cfg.readers
    ++ cfg.builders
    ++ cfg.generationReaders
    ++ cfg.serviceReaders
    ++ criticalReaders
    ++ originReaders
    ++ cfg.spaceReaders
    ++ cfg.restartUsers
    ++ cfg.tryJqUsers
    ++ cfg.tryRipgrepUsers
    ++ cfg.tryYqGoUsers
  );
  building = cfg.builders != [ ];
  trials = cfg.tryJqUsers != [ ] || cfg.tryRipgrepUsers != [ ] || cfg.tryYqGoUsers != [ ];
  activating = cfg.activationOwners != [ ];
  booting = cfg.bootOwners != [ ];
  loader = config.boot.loader.systemd-boot;
  bootPolicy = builtins.toJSON {
    schema = 1;
    version = "1";
    owners = cfg.bootOwners;
    ttl = cfg.ttlSeconds;
  };
  activationPolicy = builtins.toJSON {
    schema = 1;
    version = "1";
    owners = cfg.activationOwners;
    ttl = cfg.ttlSeconds;
  };
  probe = pkgs.callPackage ./probe.nix { };
  rule = users: {
    inherit users;
    version = "1";
  };
  # Retain the executable and its runtime closure without adding it to PATH.
  trial =
    users: output:
    rule users
    // {
      output = output.outPath;
      sandbox = (pkgs.lib.getBin pkgs.bubblewrap).outPath;
      closure = (pkgs.closureInfo { rootPaths = [ output ]; }).outPath;
    };
  policyJSON = builtins.toJSON (
    {
      schema = 1;
      ttl = cfg.ttlSeconds;
      currentSystem = rule cfg.readers;
      buildProbe =
        if !building then
          null
        else
          {
            version = "1";
            users = cfg.builders;
            # Retain the recipe, but do not realise it during system installation.
            derivation = builtins.unsafeDiscardOutputDependency probe.drvPath;
            output = builtins.unsafeDiscardStringContext probe.outPath;
          };
    }
    // lib.optionalAttrs (cfg.tryJqUsers != [ ]) {
      tryJq = trial cfg.tryJqUsers (pkgs.lib.getBin pkgs.jq);
    }
    // lib.optionalAttrs (cfg.tryRipgrepUsers != [ ]) {
      tryRipgrep = trial cfg.tryRipgrepUsers (pkgs.lib.getBin pkgs.ripgrep);
    }
    // lib.optionalAttrs (cfg.tryYqGoUsers != [ ]) {
      tryYqGo = trial cfg.tryYqGoUsers (pkgs.lib.getBin pkgs.yq-go);
    }
    // lib.optionalAttrs (cfg.generationReaders != [ ]) {
      generationReaders = rule cfg.generationReaders;
    }
    // lib.optionalAttrs (cfg.serviceReaders != [ ]) {
      serviceReaders = rule cfg.serviceReaders;
    }
    // lib.optionalAttrs (criticalReaders != [ ]) {
      criticalServices = rule criticalReaders // {
        units = criticalUnits;
      };
    }
    // lib.optionalAttrs (originReaders != [ ]) {
      programOrigin =
        rule originReaders
        // { programs = originPrograms; }
        // lib.optionalAttrs cfg.declarations.enable {
          declarationsSha256 = builtins.hashString "sha256" snapshotJSON;
        };
    }
    // lib.optionalAttrs (cfg.spaceReaders != [ ]) {
      spaceReaders = rule cfg.spaceReaders;
    }
    // lib.optionalAttrs (cfg.restartUsers != [ ] && cfg.restartUnit != null) {
      restartUserService = rule cfg.restartUsers // {
        unit = cfg.restartUnit;
      };
    }
  );
  policy = pkgs.writeText "pikanix-policy.json" policyJSON;
in
{
  options.services.pikanix = {
    enable = lib.mkEnableOption "PikaNix and its per-user capability executor";
    declarations = {
      enable = lib.mkEnableOption ''
        publishing a read-only package, service and boot declaration in
        the system output. Full Git IDs from system.configurationRevision
        are public in this file. No checkout or service contents are copied
      '';
      lockSha256 = lib.mkOption {
        type = lib.types.nullOr (lib.types.strMatching "[0-9a-f]{64}");
        default = null;
        description = ''
          Optional public SHA-256 in lowercase hex of the host flake.lock.
          Describes the declared lock file, not effective input overrides.
        '';
      };
    };
    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ./package.nix { };
      defaultText = lib.literalExpression "PikaNix from this module";
      description = "PikaNix CLI and executor package.";
    };
    readers = uidList "Local user IDs allowed to inspect the running NixOS system.";
    builders = uidList "Local user IDs allowed to realise only the fixed PikaNix probe.";
    tryJqUsers = uidList "Local user IDs allowed to try the pinned jq on a built-in JSON sample.";
    tryRipgrepUsers = uidList "Local user IDs allowed to try the pinned ripgrep on a built-in text sample.";
    tryYqGoUsers = uidList "Local user IDs allowed to try the pinned yq-go on a built-in YAML sample.";
    activationOwners = uidList ''
      Task owners for whom a local administrator may build and test a separately
      pinned NixOS candidate. Owners gain no privilege or automatic activation.
      Leave empty to disable host activation.
    '';
    bootOwners = uidList ''
      Subset of activationOwners whose administrator may separately approve
      a persistent systemd-boot change. Empty disables persistent changes.
    '';
    generationReaders = uidList "Local user IDs allowed to compare NixOS system generations.";
    serviceReaders = uidList "Local user IDs allowed to inspect failed system services.";
    criticalServiceReaders = uidList "Local user IDs allowed to inspect the status of criticalServices.";
    criticalServices = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = ''
        Up to eight distinct system service names to inspect, configured
        together with criticalServiceReaders. Use literal names ending in
        .service. The executor reads only identity, load and activity states.
      '';
    };
    programOriginReaders = uidList ''
      Local user IDs allowed to inspect the Store outputs of originPrograms
      with per-task approval. The policy publishes both IDs and names.
    '';
    originPrograms = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = ''
        Up to eight distinct program names in the running system's sw/bin,
        configured together with programOriginReaders. Use ASCII letters,
        digits or underscores, with +, - and . also allowed after the first
        character. Each name may contain up to 255 bytes. Checking package
        list membership requires separately enabling declarations.enable.
      '';
    };
    spaceReaders = uidList "Local user IDs allowed to inspect filesystem usage, Store usage and persistent GC root counts.";
    restartUsers = uidList "Local user IDs allowed to restart the specified user service.";
    restartUnit = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      description = "One fixed systemd user service to restart, configured together with restartUsers.";
    };
    ttlSeconds = lib.mkOption {
      type = lib.types.ints.between 1 120;
      default = 60;
      description = "Maximum lifetime in seconds of one executor authorization.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion = cfg.declarations.lockSha256 == null || cfg.declarations.enable;
        message = "services.pikanix.declarations.lockSha256 requires services.pikanix.declarations.enable.";
      }
      {
        assertion =
          !(building || activating)
          || (
            config.nix.enable
            && config.nix.settings.sandbox == true
            && (config.nix.settings.sandbox-fallback or true) == false
            && !config.nix.distributedBuilds
            && (config.nix.settings.builders or null) == null
          );
        message = "services.pikanix builders and activation require local sandboxed Nix builds without fallback.";
      }
      {
        assertion =
          !booting
          || (
            builtins.all (uid: builtins.elem uid cfg.activationOwners) cfg.bootOwners
            && builtins.stringLength bootPolicy <= 65536
          );
        message = "services.pikanix.bootOwners must fit the policy file and be a subset of activationOwners.";
      }
      {
        assertion =
          !booting
          || (
            loader.enable
            && config.boot.loader.efi.efiSysMountPoint == "/boot"
            && loader.xbootldrMountPoint == null
            && !loader.bootCounting.enable
            && !loader.rebootForBitlocker
            && loader.configurationLimit == null
            && loader.extraEntries == { }
            # Extra files are installed after loader.conf and could replace it.
            && loader.extraFiles == { }
            && !loader.installDeviceTree
            && config.system.boot.extraInitrd.paths == [ ]
          );
        message = "services.pikanix.bootOwners requires systemd-boot on /boot without XBOOTLDR, boot counting, generation pruning, BitLocker reboot, extra entries or files, device trees or extra initrds.";
      }
      {
        # The boot entry reader only accepts a single unquoted init path.
        # Decline incompatible parameters before a candidate reaches the ESP.
        assertion =
          !booting
          || (
            config.system.activatable
            && config.system.switch.enable
            && builtins.all (
              param:
              builtins.match ".*[[:cntrl:]].*" param == null
              && !builtins.any (part: lib.hasInfix part param) [
                "init="
                "\""
                "'"
                "\\"
              ]
            ) config.boot.kernelParams
          );
        message = "services.pikanix.bootOwners requires an activatable system with switch enabled and kernel parameters without quotes, escapes, controls or additional init= options.";
      }
      {
        assertion = builtins.stringLength activationPolicy <= 65536;
        message = "services.pikanix activation policy is too large.";
      }
      {
        assertion =
          (criticalReaders == [ ]) == (criticalUnits == [ ])
          && builtins.length criticalUnits <= 8
          && lib.unique criticalReaders == criticalReaders
          && lib.unique criticalUnits == criticalUnits
          && builtins.all validService criticalUnits;
        message = "services.pikanix.criticalServiceReaders and criticalServices must be set together without duplicates. Choose up to eight literal system service names.";
      }
      {
        assertion =
          (originReaders == [ ]) == (originPrograms == [ ])
          && builtins.length originPrograms <= 8
          && lib.unique originReaders == originReaders
          && lib.unique originPrograms == originPrograms
          && builtins.all validProgram originPrograms;
        message = "services.pikanix.programOriginReaders and originPrograms must be set together without duplicates. Choose up to eight literal ASCII program names of 1 to 255 bytes each.";
      }
      {
        assertion =
          if cfg.restartUnit == null then
            cfg.restartUsers == [ ]
          else
            cfg.restartUsers != [ ]
            && cfg.restartUnit != "pikanix-executor.service"
            && validService cfg.restartUnit;
        message = "services.pikanix.restartUsers and restartUnit must be set together. Choose one valid user service other than pikanix-executor.service.";
      }
      {
        assertion = builtins.stringLength policyJSON <= 65536;
        message = "services.pikanix policy must fit in the executor's bounded policy file.";
      }
    ];
    environment.systemPackages = [ cfg.package ];
    system.systemBuilderCommands = lib.mkIf cfg.declarations.enable ''
      test ! -e "$out/pikanix-declarations.json"
      test ! -L "$out/pikanix-declarations.json"
      install -m 0444 ${snapshot} "$out/pikanix-declarations.json"
    '';
    environment.etc."pikanix/policy.json".source = policy;
    environment.etc."pikanix/activation.json" = lib.mkIf activating {
      source = pkgs.writeText "pikanix-activation.json" activationPolicy;
    };
    environment.etc."pikanix/boot.json" = lib.mkIf booting {
      source = pkgs.writeText "pikanix-boot.json" bootPolicy;
    };
    systemd.tmpfiles.rules = lib.optional activating "d /var/lib/pikanix-activation 0700 root root -";

    systemd.user.services.pikanix-executor = lib.mkIf (users != [ ]) {
      description = "PikaNix local capability executor";
      wantedBy = [ "default.target" ];
      unitConfig.ConditionUser = map (uid: "|${toString uid}") users;
      serviceConfig = {
        ExecStart = "${cfg.package}/bin/pikanix executor serve";
        Restart = "on-failure";
        UMask = "0077";
        StateDirectory = "pikanix";
        StateDirectoryMode = "0700";
        NoNewPrivileges = true;
        PrivateUsers = true;
        PrivateTmp = true;
        ProtectSystem = "strict";
        ReadWritePaths = [ "%t" ];
        # Bubblewrap uses NETLINK_ROUTE to configure its private loopback.
        # Isolate the executor's network too. No IPv4/IPv6 sockets are allowed.
        PrivateNetwork = lib.mkIf trials true;
        RestrictAddressFamilies = [ "AF_UNIX" ] ++ lib.optional trials "AF_NETLINK";
        RestrictSUIDSGID = true;
        LockPersonality = true;
      };
    };
  };
}
