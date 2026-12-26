{ module, candidate }:
{
  name = "pikanix-boot";
  nodes.machine =
    { ... }:
    {
      imports = [ (import ./activation-guest.nix { inherit module candidate; }) ];
      virtualisation.useBootLoader = true;
      virtualisation.useEFIBoot = true;
      virtualisation.memorySize = 1024;
      boot.loader.systemd-boot.enable = true;
      boot.loader.efi.canTouchEfiVariables = true;
      boot.loader.timeout = 2;
      system.switch.enable = true;
      nix.enable = true;
      environment.etc."machine-id".text = "1234567890abcdef1234567890abcdef\n";
      services.pikanix.activationOwners = [ 1001 ];
      services.pikanix.bootOwners = [ 1000 ];
      # The trial admits an additional boot owner. The original system
      # admits that UID for runtime tests only.
      specialisation.pika.configuration.services.pikanix.bootOwners = [ 1001 ];
      # Pause after the actual EFI files have been installed. Interrupting
      # only the parent must never allow a second invocation.
      specialisation.pika.configuration.boot.loader.systemd-boot.extraInstallCommands = ''
        if test -f /run/hold-loader; then
          echo 1 >> /run/loader-updates
          touch /run/in-loader
          while ! test -f /run/release-loader; do sleep 1; done
          touch /run/loader-done
        fi
      '';
    };

  testScript = ''
    import json
    import re
    import shlex
    from datetime import timedelta

    directory = "/var/lib/pikanix-activation"
    pin = f"{directory}/candidate"
    profile = "/nix/var/nix/profiles/system"
    cli = "pikanix activation"

    def ready() -> None:
        machine.wait_for_unit("multi-user.target")
        machine.wait_for_unit("register-nix-paths.service")
        machine.wait_for_unit("pikanix-executor.service", user="alice")
        machine.wait_for_file("/run/user/1000/pikanix-executor.sock")

    def as_alice(command: str) -> str:
        return "su - alice -c " + shlex.quote("export XDG_RUNTIME_DIR=/run/user/1000; " + command)

    def checks(args: str) -> str:
        command = shlex.quote("pikanix plan " + args)
        return machine.succeed(as_alice(f"printf 'yes\\nyes\\nyes\\n' | timeout 90 script -qec {command} /dev/null"))

    def read(path: str) -> str:
        return machine.succeed(f"readlink -e {path}").strip()

    def instance(report: str) -> str:
        (result,) = re.findall(r"Instance: ([a-f0-9]{32})\b", report)
        return result

    def status(running: str, booted: str, configured: str) -> str:
        report = machine.succeed(f"{cli} boot-status")
        assert f"Running system: {running}" in report and read("/run/current-system") == running, report
        assert f"Booted system: {booted}" in report and read("/run/booted-system") == booted, report
        assert f"Observed profile: {configured} (generation " in report and read(profile) == configured, report
        assert f"Configured boot system: {configured}" in report, report
        assert "Actual next boot and service health: unverified" in report, report
        (entry,) = re.findall(r"Configured default: (nixos-[a-f0-9]{64}\.conf)", report)
        assert f"default {entry}\n" in machine.succeed("cat /boot/loader/loader.conf")
        assert f"init={configured}/init " in machine.succeed(f"cat /boot/loader/entries/{entry}")
        if booted == configured:
            assert f"Selected entry: {entry}" in report, report
        return entry

    def prepare(task: int) -> str:
        return f"{cli} prepare-boot --owner 1000 --task {task} --action persist --handoff 0"

    machine.start(allow_reboot=True)
    ready()
    base = read("/run/current-system")
    with subtest("an administrator can inspect the real ESP and build a pinned guest system"):
        machine.fail(as_alice(f"{cli} boot-status"))
        original = status(base, base, base)
        descriptor = json.loads(machine.succeed(
            "nix-instantiate --eval --strict --json --read-write-mode /etc/guest-candidate.nix"
        ))
        machine.succeed(f"ln -s {descriptor} {pin}")
        trial = json.loads(machine.succeed(f"cat {pin}"))["output"]
        assert trial != base
        machine.succeed(f"{cli} build --owner 1000")
        machine.succeed(as_alice(
            f"nix --extra-experimental-features nix-command path-info --recursive --json {trial} > candidate.json"
        ))
        tracked = checks("track candidate.json")
        assert "Check #1 saved" in tracked and tracked.count("Result: ") == 2, tracked

    with subtest("separate boot authority, exact journal upgrade and refusal after an ESP edit"):
        runtime = instance(machine.succeed(f"{cli} prepare --owner 1000 --task 7 --action trial --handoff 0"))
        machine.fail(f"{cli} boot {runtime} --candidate {trial}")
        machine.succeed(f"{cli} revoke {runtime}")
        machine.succeed(f"cp {directory}/journal.json /run/before-upgrade")
        assert json.loads(machine.succeed("cat /run/before-upgrade"))["version"] == 1
        machine.fail(as_alice(prepare(7)))
        first = instance(machine.succeed(prepare(7)))
        machine.succeed(f"cmp {directory}/journal.v1.json.bak /run/before-upgrade")
        assert json.loads(machine.succeed(f"cat {directory}/journal.json"))["version"] == 2
        run = f"{cli} boot {first} --candidate {trial}"
        machine.fail(as_alice(run))
        machine.fail(f"{cli} test {first} --candidate {trial}")
        machine.fail(f"{cli} boot {first} --candidate {base}")
        machine.succeed("touch /boot/loader/loader.tmp")
        assert status(base, base, base) == original
        machine.fail(run)
        assert read(profile) == base
        machine.succeed("unlink /boot/loader/loader.tmp")
        machine.succeed("cp /boot/loader/loader.conf /run/saved; sed -i 's/^timeout 2$/timeout 3/' /boot/loader/loader.conf")
        machine.fail(f"{cli} review {first}")
        machine.fail(run)
        assert read(profile) == base
        machine.succeed("cp /run/saved /boot/loader/loader.conf")
        machine.succeed(f"{cli} revoke {first}")
        machine.fail(run)
        assert status(base, base, base) == original

    with subtest("a temporary trial cannot grant persistent authority missing from the original profile"):
        live = instance(machine.succeed(f"{cli} prepare --owner 1000 --task 6 --action test --handoff 0"))
        machine.succeed(f"{cli} test {live} --candidate {trial}")
        ready()
        assert status(trial, base, base) == original
        assert 1001 in json.loads(machine.succeed("cat /etc/pikanix/boot.json"))["owners"]
        denied = machine.fail(f"{cli} prepare-boot --owner 1001 --task 6 --action persist --handoff 0 2>&1")
        assert "original profile lacks recovery authority" in denied, denied
        allowed = instance(machine.succeed(prepare(6)))
        machine.succeed(f"{cli} revoke {allowed}")
        restore = instance(machine.succeed(f"{cli} prepare-rollback {live} --action undo"))
        machine.succeed(f"{cli} rollback {restore} --candidate {base}")
        ready()
        assert status(base, base, base) == original

    with subtest("register a generation and update the default without changing the live system"):
        change = instance(machine.succeed(prepare(7)))
        review = machine.succeed(f"{cli} review {change}")
        assert f"Configured default: {original}" in review and f"Candidate: {trial}" in review, review
        run = f"{cli} boot {change} --candidate {trial}"
        result = machine.succeed(run)
        assert "Phase: Succeeded" in result and "Registered generation:" in result, result
        assert "Loader command exited successfully" in result, result
        assert f"Selected entry: {original}" in result, result
        assert read(f"{directory}/previous-{change}") == base
        selected = status(base, base, trial)
        assert selected != original
        machine.fail("test -f /etc/pikanix-trial")
        machine.fail(run)
        machine.fail(f"{cli} prepare-rollback {change} --action restore")

    with subtest("a newer handoff can test the pending target without losing its separate boot recovery"):
        preview = instance(machine.succeed(f"{cli} prepare --owner 1000 --task 7 --action preview --handoff 1"))
        machine.succeed(f"{cli} test {preview} --candidate {trial}")
        ready()
        assert status(trial, base, trial) == selected
        revert = instance(machine.succeed(f"{cli} prepare-rollback {preview} --action undo-preview"))
        machine.succeed(f"{cli} rollback {revert} --candidate {base}")
        ready()
        assert status(base, base, trial) == selected
        machine.fail(f"{cli} prepare --owner 1000 --task 7 --action stale --handoff 0")

    with subtest("a real firmware boot confirms the new default and resumes the original check"):
        machine.reboot()
        ready()
        assert status(trial, trial, trial) == selected
        machine.succeed("test -f /etc/pikanix-trial")
        result = checks("verify 1")
        assert "Different boot" in result and "Running: match" in result and "Booted: match" in result, result
        assert "Running vs baseline: different" in result, result
        saved = machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json"))
        checks("verify 1")
        assert machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json")) == saved

    with subtest("restoring the former profile needs its own approval and a separate boot"):
        review = machine.succeed(f"{cli} prepare-boot-rollback {change} --action restore")
        assert "Handoff: 1" in review, review
        rollback = instance(review)
        machine.fail(f"{cli} boot {rollback} --candidate {base}")
        machine.fail(f"{cli} boot-rollback {rollback} --candidate {trial}")
        undo = f"{cli} boot-rollback {rollback} --candidate {base}"
        assert "Phase: Succeeded" in machine.succeed(undo)
        machine.fail(undo)
        restored = status(trial, trial, base)
        assert restored != selected
        machine.reboot()
        ready()
        assert status(base, base, base) == restored
        machine.fail("test -f /etc/pikanix-trial")
        result = checks("verify 1")
        assert "Booted: different" in result and "Running vs baseline: match" in result, result

    with subtest("an interrupted loader receipt leaves a durable dispatch and cannot replay"):
        lost = instance(machine.succeed(prepare(8)))
        run = f"{cli} boot {lost} --candidate {trial}"
        machine.succeed(f"touch /run/hold-loader; {run} >/run/pikanix-boot-output 2>&1 </dev/null & echo $! >/run/parent")
        machine.wait_for_file("/run/in-loader", timeout=timedelta(seconds=60))
        machine.fail(prepare(9))
        machine.succeed("kill -STOP $(cat /run/parent); touch /run/release-loader")
        machine.wait_for_file("/run/loader-done", timeout=timedelta(seconds=30))
        machine.succeed("kill -KILL $(cat /run/parent)")
        machine.wait_until_succeeds(f"{cli} show")
        final_entry = status(base, base, trial)
        assert "Loader exit unknown" in machine.succeed(f"{cli} reconcile {lost}")
        machine.fail(run)
        machine.fail(prepare(9))
        ack = f"{cli} acknowledge {lost}"
        approval = f"--profile {trial} --entry {final_entry}"
        machine.fail(f"{ack} --running {base} {approval}")
        assert machine.succeed("wc -l </run/loader-updates").strip() == "1"

    with subtest("after reboot, fresh observations allow acknowledgement without inventing success"):
        machine.reboot()
        ready()
        assert status(trial, trial, trial) == final_entry
        machine.fail(f"{ack} --running {trial} {approval}")
        result = machine.succeed(f"{cli} reconcile {lost}")
        assert f"First observation: {base}" in result and f"Running when checked: {trial}" in result, result
        machine.fail(f"{ack} --running {trial}")
        machine.fail(f"{ack} --running {trial} --profile {base} --entry {final_entry}")
        machine.fail(f"{ack} --running {trial} --profile {trial} --entry {restored}")
        result = machine.succeed(f"{ack} --running {trial} {approval}")
        assert "Loader exit unknown" in result and "acknowledged" in result, result
        assert "Phase: Succeeded" not in result, result
        machine.fail(run)
  '';
}
