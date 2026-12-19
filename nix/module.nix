{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.pikanix;
  uidList =
    description:
    lib.mkOption {
      type = lib.types.listOf (lib.types.ints.between 1 4294967294);
      default = [ ];
      inherit description;
    };
  users = lib.unique (cfg.readers ++ cfg.builders);
  building = cfg.builders != [ ];
  probe = pkgs.callPackage ./probe.nix { };
  policy = pkgs.writeText "pikanix-policy.json" (
    builtins.toJSON {
      schema = 1;
      ttl = cfg.ttlSeconds;
      currentSystem = {
        version = "1";
        users = cfg.readers;
      };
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
  );
in
{
  options.services.pikanix = {
    enable = lib.mkEnableOption "PikaNix and its per-user capability executor";
    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ./package.nix { };
      defaultText = lib.literalExpression "PikaNix from this module";
      description = "PikaNix CLI and executor package.";
    };
    readers = uidList "Local user IDs allowed to inspect the running NixOS system.";
    builders = uidList "Local user IDs allowed to realise only the fixed PikaNix probe.";
    ttlSeconds = lib.mkOption {
      type = lib.types.ints.between 1 120;
      default = 60;
      description = "Maximum lifetime in seconds of one executor authorization.";
    };
  };

  config = lib.mkIf cfg.enable {
    assertions = [
      {
        assertion =
          !building
          || (
            config.nix.enable
            && config.nix.settings.sandbox == true
            && (config.nix.settings.sandbox-fallback or true) == false
            && !config.nix.distributedBuilds
            && (config.nix.settings.builders or null) == null
          );
        message = "services.pikanix.builders requires local sandboxed Nix builds without fallback.";
      }
      {
        assertion = builtins.stringLength (builtins.toJSON (cfg.readers ++ cfg.builders)) < 64000;
        message = "services.pikanix UID lists must fit in the executor's bounded policy file.";
      }
    ];
    environment.systemPackages = [ cfg.package ];
    environment.etc."pikanix/policy.json".source = policy;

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
        RestrictAddressFamilies = [ "AF_UNIX" ];
        RestrictSUIDSGID = true;
        LockPersonality = true;
      };
    };
  };
}
