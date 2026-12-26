{ module, candidate }:
{
  name = "pikanix-activation";
  nodes.machine =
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
    };

  testScript = ''
    import json
    import re
    import shlex

    def ready() -> None:
        machine.wait_for_unit("multi-user.target")
        machine.wait_for_unit("register-nix-paths.service")
        machine.wait_for_unit("pikanix-executor.service", user="alice")
        machine.wait_for_file("/run/user/1000/pikanix-executor.sock")

    machine.start(allow_reboot=True)
    ready()
    directory = "/var/lib/pikanix-activation"
    pin = f"{directory}/candidate"
    profile = "/nix/var/nix/profiles/system"
    baseline = machine.succeed("readlink -e /run/current-system").strip()
    cli = "pikanix activation"
    build = f"{cli} build --owner 1000"

    def prepare(task: int) -> str:
        return f"{cli} prepare --owner 1000 --task {task} --action trial --handoff 0"

    def as_alice(command: str) -> str:
        return "su - alice -c " + shlex.quote("export XDG_RUNTIME_DIR=/run/user/1000; " + command)

    def checks(args: str) -> str:
        command = shlex.quote("pikanix plan " + args)
        return machine.succeed(as_alice(f"printf 'yes\\nyes\\nyes\\n' | timeout 90 script -qec {command} /dev/null"))

    def boot_targets() -> str:
        return machine.succeed(
            f"readlink {profile} && readlink -e {profile} && "
            "(readlink /run/booted-system || true) && "
            "if test -d /boot; then find /boot -type f -exec sha256sum {} + | sort; fi"
        )

    with subtest("only the guest administrator can pin and build a fixed candidate"):
        assert machine.succeed(f"stat -c '%u:%a' {directory}").strip() == "0:700"
        machine.succeed(f"nix-env --profile {profile} --set {baseline}")
        targets = boot_targets()
        assert baseline in targets
        machine.fail(build)
        descriptor = json.loads(machine.succeed(
            "nix-instantiate --eval --strict --json --read-write-mode /etc/guest-candidate.nix"
        ))
        assert re.fullmatch(r"/nix/store/[a-z0-9]{32}-pikanix-candidate\.json", descriptor), descriptor
        machine.fail(as_alice(f"ln -s {descriptor} {pin}"))
        machine.succeed(f"ln -s {descriptor} {pin}")
        recipe = json.loads(machine.succeed(f"cat {pin}"))
        drv = recipe["derivation"]
        output = recipe["output"]
        assert recipe["schema"] == 1
        assert re.fullmatch(r"/nix/store/[a-z0-9]{32}-nixos-system-pikanix-trial\.drv", drv), drv
        assert re.fullmatch(r"/nix/store/[a-z0-9]{32}-nixos-system-pikanix-trial", output), output
        machine.succeed(f"nix-store --check-validity {baseline} {descriptor} {drv}")
        assert drv in machine.succeed(f"nix-store --query --references {descriptor}").split()
        assert machine.succeed(f"nix-store --query --outputs {drv}").strip() == output
        machine.fail(f"nix-store --check-validity {output}")
        machine.fail(as_alice(build))
        machine.fail(f"{cli} build --owner 1001")
        machine.succeed(build)
        machine.succeed(f"nix-store --check-validity {output}")
        assert machine.succeed(f"nix-store --query --deriver {output}").strip() == drv
        assert machine.succeed("readlink -e /run/current-system").strip() == baseline

    with subtest("baseline reads require the owner and leave the running system untouched"):
        machine.succeed(as_alice(
            f"nix --extra-experimental-features nix-command path-info --recursive --json {output} > candidate.json"
        ))
        tracked = checks("track candidate.json")
        assert "Check #1 saved" in tracked and tracked.count("Result: ") == 2, tracked
        assert machine.succeed("readlink /run/current-system").strip() == baseline

    def review() -> str:
        report = machine.succeed(prepare(17))
        assert f"Candidate: {output}" in report and "test" in report, report
        assert re.search(r"Added Store paths: [1-9]\d*", report), report
        (instance,) = re.findall(r"Instance: ([a-f0-9]{32})\b", report)
        assert instance in machine.succeed(f"{cli} show")
        reviewed = machine.succeed(f"{cli} review {instance}")
        assert f"Instance: {instance}" in reviewed and f"Candidate: {output}" in reviewed
        return instance

    with subtest("one outstanding review, exact candidate and revocable instance"):
        machine.fail(as_alice(prepare(17)))
        first = review()
        machine.fail(prepare(18))
        attempt = f"{cli} test {first} --candidate {output}"
        for command in (f"{cli} show", f"{cli} revoke {first}", attempt):
            machine.fail(as_alice(command))
        machine.fail(f"{cli} test {first} --candidate {baseline}")
        machine.succeed(f"unlink {pin}")
        machine.fail(attempt)
        machine.succeed(f"ln -s {descriptor} {pin}")
        machine.succeed(f"{cli} revoke {first}")
        machine.fail(attempt)
        assert machine.succeed("readlink -e /run/current-system").strip() == baseline
        machine.fail("test -e /etc/pikanix-trial")

    with subtest("test switches the live guest once and leaves its profile and boot targets alone"):
        second = review()
        assert second != first
        machine.fail(attempt)
        activate = f"{cli} test {second} --candidate {output}"
        result = machine.succeed(activate)
        assert "Phase: Succeeded" in result, result
        assert machine.succeed("readlink -e /run/current-system").strip() == output
        assert machine.succeed("cat /etc/pikanix-trial").strip() == "active"
        assert boot_targets() == targets
        machine.fail(activate)
        assert "Phase: Succeeded" in machine.succeed(f"{cli} show")
        ready()
        live = checks("verify --live 1")
        assert "Running: match" in live and "Running vs baseline: different" in live, live

    with subtest("the original approval cannot authorize a rollback"):
        machine.fail(f"{cli} rollback {second} --candidate {baseline}")
        report = machine.succeed(f"{cli} prepare-rollback {second} --action restore")
        (rollback,) = re.findall(r"Instance: ([a-f0-9]{32})\b", report)
        assert f"Candidate: {baseline}" in report and rollback != second, report
        machine.fail(f"{cli} test {rollback} --candidate {baseline}")
        machine.fail(f"{cli} rollback {rollback} --candidate {output}")
        undo = f"{cli} rollback {rollback} --candidate {baseline}"
        assert "Phase: Succeeded" in machine.succeed(undo)
        machine.fail(undo)
        ready()
        assert boot_targets() == targets
        machine.fail("test -e /etc/pikanix-trial")
        restored = checks("verify --recovery 1")
        assert "Running vs baseline: match" in restored, restored
        assert "Running: different" in restored, restored

    with subtest("lost exit after a real runtime change cannot cause a replay"):
        # Suspend only the parent CLI after it has forked the activation
        # program. Its separately durable dispatch is now the recovery point.
        report = machine.succeed(prepare(18))
        (lost,) = re.findall(r"Instance: ([a-f0-9]{32})\b", report)
        run = f"{cli} test {lost} --candidate {output}"
        machine.succeed(f"touch /run/hold-trial; {run} >/run/activation-output 2>&1 </dev/null & echo $! >/run/activation-pid")
        machine.wait_for_file("/run/in-trial")
        machine.succeed("kill -STOP $(cat /run/activation-pid); touch /run/release-trial")
        machine.wait_until_succeeds(f"test $(readlink /run/current-system) = {output}")
        machine.succeed("kill -KILL $(cat /run/activation-pid)")
        machine.wait_until_succeeds(f"{cli} show")
        assert "Exit unknown" in machine.succeed(f"{cli} reconcile {lost}")
        machine.fail(run)
        machine.fail(prepare(19))
        machine.fail(f"{cli} acknowledge {lost} --running {output}")
        assert machine.succeed("wc -l </run/trial-effects").strip() == "1"

    with subtest("a real reboot can close the unresolved effect without manufacturing success"):
        before = machine.succeed("cat /proc/sys/kernel/random/boot_id")
        machine.reboot()
        ready()
        assert machine.succeed("cat /proc/sys/kernel/random/boot_id") != before
        assert machine.succeed("readlink /run/current-system").strip() == baseline
        machine.fail(f"{cli} acknowledge {lost} --running {baseline}")
        evidence = machine.succeed(f"{cli} reconcile {lost}")
        assert "Exit unknown" in evidence and f"First observation: {output}" in evidence
        assert f"Running when checked: {baseline}" in evidence and before.strip() in evidence
        acknowledged = machine.succeed(f"{cli} acknowledge {lost} --running {baseline}")
        assert "Exit unknown" in acknowledged and "acknowledged" in acknowledged, acknowledged
        machine.fail(run)
        machine.fail(prepare(18))
        after = checks("verify 1")
        assert "Different boot" in after and "Running vs baseline: match" in after, after
        saved = machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json"))
        checks("verify 1")
        assert machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json")) == saved
  '';
}
