{
  module,
  candidate,
  pkgs,
}:
let
  systemClosure = node: pkgs.closureInfo { rootPaths = [ node.system.build.toplevel ]; };
in
{
  name = "pikanix-boot";
  nodes.machine =
    { lib, pkgs, ... }:
    {
      imports = [ (import ./activation-guest.nix { inherit module candidate; }) ];
      virtualisation.useBootLoader = true;
      virtualisation.useEFIBoot = true;
      virtualisation.fileSystems."/boot".options = [ "umask=0077" ];
      virtualisation.memorySize = 1024;
      boot.loader.systemd-boot.enable = true;
      boot.loader.efi.canTouchEfiVariables = true;
      boot.loader.timeout = 2;
      system.switch.enable = true;
      nix.enable = true;
      environment.etc."machine-id".text = "1234567890abcdef1234567890abcdef\n";
      services.pikanix.activationOwners = [ 1001 ];
      services.pikanix.bootOwners = [ 1000 ];
      services.pikanix.declarations = {
        enable = true;
        lockSha256 = builtins.hashString "sha256" "test inputs";
      };
      system.configurationRevision = lib.concatStrings (lib.replicate 40 "1");
      specialisation.pika.configuration.system.configurationRevision = lib.mkForce (
        lib.concatStrings (lib.replicate 40 "2")
      );
      services.pikanix.criticalServiceReaders = [ 1000 ];
      services.pikanix.criticalServices = [ "pikanix-monitor.service" ];
      # Removing a boot dependency leaves a loaded, inactive service.
      # Failed-unit lists alone cannot distinguish the two generations.
      systemd.services.pikanix-monitor = {
        wantedBy = [ "multi-user.target" ];
        serviceConfig.ExecStart = "${pkgs.coreutils}/bin/sleep infinity";
      };
      specialisation.pika.configuration.systemd.services.pikanix-monitor.wantedBy = lib.mkForce [ ];
      specialisation.pika.configuration.services.pikanix.criticalServices = [
        "systemd-journald.service"
      ];
      # The trial admits an additional boot owner. The original system
      # admits that UID for runtime tests only.
      specialisation.pika.configuration.services.pikanix.bootOwners = [ 1001 ];
      # Exercise a lost runtime rollback receipt while a separately approved
      # boot target is still pending. Set the marker only after the trial.
      system.activationScripts.pikanix-interrupt-restore.text = ''
        if test -f /run/hold-restore; then
          touch /run/in-restore
          while ! test -f /run/release-restore; do sleep 1; done
        fi
      '';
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

  testScript = { nodes, ... }: ''
    import json
    import re
    import shlex
    from datetime import timedelta
    from pathlib import Path

    directory = "/var/lib/pikanix-activation"
    pin = f"{directory}/candidate"
    profile = "/nix/var/nix/profiles/system"
    cli = "pikanix activation"

    def ready() -> None:
        machine.wait_for_unit("multi-user.target")
        machine.wait_for_unit("register-nix-paths.service")
        machine.wait_for_unit("pikanix-executor.service", user="alice")
        machine.wait_for_file("/run/user/1000/pikanix-executor.sock")
        # The user executor must work without access to the ESP.
        machine.succeed("test -s /boot/loader/random-seed && test -s /boot/loader/loader.conf")
        machine.succeed(as_alice("test ! -r /boot/loader/random-seed && test ! -r /boot/loader/loader.conf"))

    def as_alice(command: str) -> str:
        return "su - alice -c " + shlex.quote("export XDG_RUNTIME_DIR=/run/user/1000; " + command)

    def checks(args: str) -> str:
        command = shlex.quote("pikanix plan " + args)
        return machine.succeed(as_alice(f"printf 'yes\\nyes\\nyes\\nyes\\n' | timeout 90 script -qec {command} /dev/null"))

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
    with subtest("the initial guest matches the built system and its entire registered closure"):
        assert base == "${nodes.machine.system.build.toplevel}", base
        expected = set(Path("${systemClosure nodes.machine}/store-paths").read_text().splitlines())
        machine.succeed(f"nix-store -qR {shlex.quote(base)} > /run/pikanix-closure")
        registered = set(machine.succeed("cat /run/pikanix-closure").splitlines())
        assert base in expected and registered == expected, (len(expected), len(registered), sorted(expected ^ registered)[:5])
        machine.succeed(
            "xargs -r -n 48 nix-store --verify-path < /run/pikanix-closure > /run/pikanix-integrity 2>&1 "
            "|| { tail -n 30 /run/pikanix-integrity; exit 1; }"
        )
        print(f"Verified registered contents of {len(registered)} Nix paths")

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

    verify_images = f"{cli} boot-status --verify-images"

    with subtest("an opt-in read checks the configured images even when a same-size edit leaves the entry unchanged"):
        machine.fail(as_alice(verify_images))
        valid = machine.succeed(verify_images)
        for label in ("Kernel image", "Initrd image", "Kernel options"):
            assert f"{label}: match" in valid, valid
        assert "Signatures and actual loaded bytes unverified" in valid, valid
        for field, label, other_label in (("linux", "Kernel image", "Initrd image"), ("initrd", "Initrd image", "Kernel image")):
            entry_path = f"/boot/loader/entries/{original}"
            suffix = machine.succeed(f"awk '$1 == \"{field}\" {{print $2}}' {entry_path}").strip()
            assert re.fullmatch(r"/EFI/nixos/[a-zA-Z0-9._+-]+\.efi", suffix)
            path = "/boot" + suffix
            checksum = machine.succeed(f"sha256sum {path}")
            first_byte = machine.succeed(f"od -An -N1 -tu1 {path}").strip()
            replacement = "X" if first_byte != "88" else "Y"
            machine.succeed(f"dd if={path} of=/run/pika-test-byte bs=1 count=1 status=none")
            try:
                machine.succeed(f"printf {replacement} | dd of={path} conv=notrunc bs=1 count=1 status=none")
                assert status(base, base, base) == original
                code, bad = machine.execute(verify_images + " 2>&1")
                assert code == 1 and f"{label}: different" in bad and f"{other_label}: match" in bad, bad
                assert "init=" not in bad and "Kernel options: match" in bad, bad
            finally:
                machine.succeed(f"dd if=/run/pika-test-byte of={path} conv=notrunc bs=1 count=1 status=none")
            assert machine.succeed(f"sha256sum {path}") == checksum
        assert machine.succeed(verify_images) == valid
        machine.succeed(f"test ! -e {directory}/journal.json")

    with subtest("the guest publishes data-only declarations alongside the exact system output"):
        snapshot = "pikanix-declarations.json"
        for system, rev in [(base, "1" * 40), (trial, "2" * 40)]:
            machine.succeed(f"test -f {system}/{snapshot} && test ! -L {system}/{snapshot}")
            machine.fail(as_alice(f"test -w {system}/{snapshot}"))
            raw = machine.succeed(as_alice(f"cat {system}/{snapshot}"))
            data = json.loads(raw)
            assert data["configurationRevision"] == rev and len(data["lockSha256"]) == 64
            assert "system" not in data and "sleep infinity" not in raw and "hold-loader" not in raw
        preview = machine.succeed(as_alice(f"pikanix plan preview --from-store {base} {trial} --all"))
        assert "Revision: different. Lock digest: match." in preview, preview
        assert "Changed service: pikanix-monitor.service" in preview, preview
        assert "Current checkout and effective build inputs: unverified" in preview, preview
        machine.fail(as_alice("test -e .local/state/pikanix/tasks.json"))
        machine.wait_for_unit("pikanix-monitor.service")
        tracked = checks(f"track --from-store --critical {trial}")
        assert "Check #1 saved" in tracked and tracked.count("Result: ") == 3, tracked
        assert "Candidate declared configuration revision: " + "2" * 40 in tracked, tracked
        assert "Configured system services: pikanix-monitor.service" in tracked, tracked
        assert "pikanix-monitor.service: running" in tracked, tracked
        proposal_cmd = as_alice("pikanix plan preview --change 1 --from-store --all")
        saved = machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json"))
        proposal_preview = machine.succeed(proposal_cmd)
        assert "Tracked change #1" in proposal_preview and proposal_preview.endswith(preview), proposal_preview
        assert machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json")) == saved
        cap = "systemd.critical-services"
        task = machine.succeed(as_alice(
            "pikanix task create --goal status --scope systemd:critical-services --read-only --constraint local --acceptance checked"
        )).strip()
        review = machine.succeed(as_alice(f"pikanix policy explain {task} {cap} --version 1"))
        assert "Configured system services: pikanix-monitor.service" in review, review
        (approval,) = re.findall(r"^Approve: (.+)$", review, re.MULTILINE)
        assert shlex.split(approval) == ["pikanix", "policy", "approve", task, cap, "--version", "1",
                                         "--handoff", "0", "--baseline", base], review

    with subtest("separate boot authority, exact journal upgrade and refusal after an ESP edit"):
        runtime = instance(machine.succeed(f"{cli} prepare --owner 1000 --task 7 --action trial --handoff 0"))
        machine.fail(f"{cli} boot {runtime} --candidate {trial}")
        machine.succeed(f"{cli} revoke {runtime}")
        machine.succeed(f"cp {directory}/journal.json /run/before-upgrade")
        assert json.loads(machine.succeed("cat /run/before-upgrade"))["version"] == 1
        dry = machine.succeed(prepare(7) + " --preview --declarations --all")
        assert "Preview only" in dry and "Instance:" not in dry, dry
        assert "Revision: different. Lock digest: match." in dry and "Changed service: pikanix-monitor.service" in dry, dry
        assert "persistent system profile" in dry and f"Store comparison base: {base}" in dry, dry
        machine.succeed(f"cmp {directory}/journal.json /run/before-upgrade && test ! -e {directory}/journal.v1.json.bak")
        assert status(base, base, base) == original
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
        machine.fail(f"{cli} prepare-boot --owner 1001 --task 6 --action persist --handoff 0 --preview")
        dry = machine.succeed(prepare(6) + " --preview --declarations --all")
        assert f"Store comparison base: {base}" in dry and f"Baseline: {trial}" in dry, dry
        assert dry.count("Baseline:") == 1 and dry.count("Candidate:") == 1, dry
        assert "Revision: different." in dry and "Changed service: pikanix-monitor.service" in dry, dry
        allowed = instance(machine.succeed(prepare(6)))
        machine.succeed(f"{cli} revoke {allowed}")
        restore = instance(machine.succeed(f"{cli} prepare-rollback {live} --action undo"))
        machine.succeed(f"{cli} rollback {restore} --candidate {base}")
        ready()
        assert status(base, base, base) == original

    with subtest("register a generation and update the default without changing the live system"):
        change = instance(machine.succeed(prepare(7)))
        review = machine.succeed(f"{cli} review {change} --declarations")
        assert "Changed service: pikanix-monitor.service" in review and "Revision: different." in review, review
        assert f"Configured default: {original}" in review and f"Candidate: {trial}" in review, review
        run = f"{cli} boot {change} --candidate {trial}"
        result = machine.succeed(run)
        assert "Phase: Succeeded" in result and "Registered generation:" in result, result
        assert "Loader command exited successfully" in result, result
        assert f"Selected entry: {original}" in result, result
        assert read(f"{directory}/previous-{change}") == base
        selected = status(base, base, trial)
        assert f"Configured boot system: {trial}" in machine.succeed(verify_images)
        assert selected != original
        # The firmware still reports the original boot. Only change the
        # configured default to an otherwise valid entry with extra options.
        entries = "/boot/loader/entries"
        loader = "/boot/loader/loader.conf"
        machine.succeed(f"sed '/^options /s/$/ pika-test=changed/' {entries}/{selected} >/run/pika-alternate")
        digest = machine.succeed("sha256sum /run/pika-alternate").split()[0]
        assert re.fullmatch(r"[0-9a-f]{64}", digest)
        alternate = f"nixos-{digest}.conf"
        assert alternate not in (original, selected)
        machine.succeed(f"cp {loader} /run/pika-loader && test ! -e {entries}/{alternate} && cp /run/pika-alternate {entries}/{alternate}")
        try:
            machine.succeed(f"sed -i 's/^default .*$/default {alternate}/' {loader}")
            assert status(base, base, trial) == alternate
            code, changed = machine.execute(verify_images + " 2>&1")
            assert code == 1 and "Kernel options: different" in changed and "pika-test" not in changed, changed
            assert f"Selected entry: {original}" in changed and "Kernel image: match" in changed, changed
            drifted = machine.fail(f"{cli} recovery 2>&1")
            assert "Rollback unavailable" in drifted and "--preview" not in drifted, drifted
        finally:
            machine.succeed(f"cp /run/pika-loader {loader} && unlink {entries}/{alternate}")
        assert status(base, base, trial) == selected
        machine.fail("test -f /etc/pikanix-trial")
        machine.fail(run)
        machine.fail(f"{cli} prepare-rollback {change} --action restore")

    with subtest("a newer handoff can test the pending target without losing its separate boot recovery"):
        preview = instance(machine.succeed(f"{cli} prepare --owner 1000 --task 7 --action preview --handoff 1"))
        machine.succeed(f"{cli} test {preview} --candidate {trial}")
        ready()
        assert status(trial, base, trial) == selected
        journal = machine.succeed(f"sha256sum {directory}/journal.json")
        options = machine.succeed(f"{cli} recovery")
        assert f"Runtime rollback of: {preview}" in options and f"Boot rollback of: {change}" in options, options
        assert f"prepare-boot-rollback {change} --action " in options and options.count("--preview") == 2, options
        assert options.count("Handoff: 1") == 2 and "Instance:" not in options, options
        assert "restore runtime first" in options and "boot first" in options, options
        assert machine.succeed(f"sha256sum {directory}/journal.json") == journal
        # If one root is missing, preserve the independent boot result
        # without offering a fallback to some older runtime trial.
        runtime_root = f"{directory}/previous-{preview}"
        machine.succeed(f"mv {runtime_root} {runtime_root}.saved")
        try:
            partial = machine.fail(f"{cli} recovery 2>&1")
            assert "Rollback unavailable" in partial and "prepare-rollback" not in partial, partial
            assert f"prepare-boot-rollback {change} --action " in partial, partial
            assert machine.succeed(f"sha256sum {directory}/journal.json") == journal
        finally:
            machine.succeed(f"mv {runtime_root}.saved {runtime_root}")
        revert = instance(machine.succeed(f"{cli} prepare-rollback {preview} --action undo-preview"))
        machine.succeed(f"{cli} rollback {revert} --candidate {base}")
        ready()
        assert status(base, base, trial) == selected
        options = machine.succeed(f"{cli} recovery")
        assert f"Boot rollback of: {change}" in options and "Runtime rollback of:" not in options, options
        assert "Handoff: 1" in options and f"Recovery target: {base}" in options, options
        machine.fail(f"{cli} prepare --owner 1000 --task 7 --action stale --handoff 0")

    with subtest("an interrupted runtime rollback preserves the independent boot option after review"):
        extra = instance(machine.succeed(f"{cli} prepare --owner 1000 --task 7 --action try-again --handoff 1"))
        machine.succeed(f"{cli} test {extra} --candidate {trial}")
        ready()
        lost_restore = instance(machine.succeed(f"{cli} prepare-rollback {extra} --action restore-again"))
        restore_cmd = f"{cli} rollback {lost_restore} --candidate {base}"
        machine.succeed(f"touch /run/hold-restore; {restore_cmd} >/run/restore-output 2>&1 </dev/null & echo $! >/run/restore-pid")
        machine.wait_for_file("/run/in-restore", timeout=timedelta(seconds=60))
        machine.succeed("kill -STOP $(cat /run/restore-pid); touch /run/release-restore")
        machine.wait_until_succeeds(f"test $(readlink /run/current-system) = {base}")
        machine.succeed("kill -KILL $(cat /run/restore-pid)")
        machine.wait_until_succeeds(f"{cli} show")
        assert status(base, base, trial) == selected
        assert "Do not replay" in machine.fail(f"{cli} recovery 2>&1")
        machine.fail(restore_cmd)

    with subtest("a real firmware boot confirms the new default and resumes the original check"):
        machine.reboot()
        ready()
        assert status(trial, trial, trial) == selected
        assert "Exit unknown" in machine.succeed(f"{cli} reconcile {lost_restore}")
        machine.succeed(f"{cli} acknowledge {lost_restore} --running {trial}")
        journal = machine.succeed(f"sha256sum {directory}/journal.json")
        uncertain = machine.fail(f"{cli} recovery 2>&1")
        assert lost_restore in uncertain and "rollback remains unverified" in uncertain, uncertain
        assert f"prepare-boot-rollback {change} " in uncertain and uncertain.count("--preview") == 1, uncertain
        assert "prepare-rollback" not in uncertain and "No recorded rollback source" not in uncertain, uncertain
        assert machine.succeed(f"sha256sum {directory}/journal.json") == journal
        machine.succeed("test -f /etc/pikanix-trial")
        prior = machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json"))
        machine.fail(as_alice(approval))
        assert machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json")) == prior
        result = checks("verify 1")
        assert "Different boot" in result and "Running: match" in result and "Booted: match" in result, result
        assert "Running vs baseline: different" in result, result
        machine.fail("systemctl is-active --quiet pikanix-monitor.service")
        machine.fail("systemctl is-failed --quiet pikanix-monitor.service")
        change_state = "pikanix-monitor.service: running -> inactive"
        assert change_state in result, result
        assert "systemd-journald.service: outside selection -> running" in result, result
        saved = machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json"))
        assert change_state in checks("verify 1")
        related = machine.succeed(as_alice("pikanix plan diff 1 2 --from-store"))
        assert "Revision: different. Lock digest: match." in related, related
        # The generated unit also contains an [Install] section for WantedBy.
        assert "pikanix-monitor.service: changed unit, wantedBy" in related, related
        assert "Cause unverified" in related, related
        plain = machine.succeed(as_alice("pikanix plan diff 1 2"))
        assert change_state in plain and "System declarations" not in plain, plain
        report = machine.succeed(as_alice("pikanix plan report --change 1 --from-store"))
        assert machine.succeed(proposal_cmd) == proposal_preview
        machine.fail(as_alice("pikanix plan preview --change 2 --from-store"))
        assert "Check #1 Baseline   Boot 1   3/3 verified" in report, report
        assert "Check #2 After reboot   Boot 2   3/3 verified" in report, report
        assert change_state in report and "Revision: different. Lock digest: match." in report, report
        assert "pikanix-monitor.service: changed unit, wantedBy" in report, report
        assert machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json")) == saved

    with subtest("restoring the former profile needs its own approval and a separate boot"):
        journal = machine.succeed(f"sha256sum {directory}/journal.json")
        dry = machine.succeed(f"{cli} prepare-boot-rollback {change} --action restore --preview --declarations")
        assert "Handoff: 1" in dry and "Instance:" not in dry and f"Boot rollback of: {change}" in dry, dry
        assert f"Store comparison base: {trial}" in dry and f"Candidate: {base}" in dry, dry
        assert "Before declared configuration revision: " + "2" * 40 in dry, dry
        assert "After declared configuration revision: " + "1" * 40 in dry, dry
        assert machine.succeed(f"sha256sum {directory}/journal.json") == journal
        assert status(trial, trial, trial) == selected
        review = machine.succeed(f"{cli} prepare-boot-rollback {change} --action restore")
        assert "Handoff: 1" in review, review
        rollback = instance(review)
        machine.fail(f"{cli} boot {rollback} --candidate {base}")
        machine.fail(f"{cli} boot-rollback {rollback} --candidate {trial}")
        undo = f"{cli} boot-rollback {rollback} --candidate {base}"
        assert "Phase: Succeeded" in machine.succeed(undo)
        machine.fail(undo)
        restored = status(trial, trial, base)
        assert f"Configured boot system: {base}" in machine.succeed(verify_images)
        assert restored != selected
        machine.reboot()
        ready()
        assert status(base, base, base) == restored
        machine.fail("test -f /etc/pikanix-trial")
        result = checks("verify 1")
        assert "Booted: different" in result and "Running vs baseline: match" in result, result
        machine.wait_for_unit("pikanix-monitor.service")
        assert "pikanix-monitor.service: inactive -> running" in result, result
        assert "systemd-journald.service: running -> outside selection" in result, result
        restored_source = machine.succeed(as_alice("pikanix plan diff 1 3 --from-store"))
        assert "Revision: match. Lock digest: match." in restored_source, restored_source
        assert "Running: different" in restored_source, restored_source
        assert machine.succeed(as_alice("pikanix plan diff 1 2 --from-store")) == related

    with subtest("a saved change links the original observations, trial and restoration without live checks"):
        saved = machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json"))
        plain_report = machine.succeed(as_alice("pikanix plan report --change 1"))
        assert "Check #3 After reboot   Boot 3   3/3 verified" in plain_report, plain_report
        assert "Check #2 After reboot   Boot 2   3/3 verified" in plain_report, plain_report
        assert "Running vs previous: different" in plain_report and "Running vs baseline: match" in plain_report, plain_report
        assert "pikanix-monitor.service: inactive -> running" in plain_report, plain_report
        assert "Local declarations" not in plain_report and "application health: unverified" in plain_report, plain_report
        summary = machine.succeed(as_alice("pikanix plan report --change 1 --json"))
        assert not any(value in summary for value in ("/nix/store", "pikanix-monitor", "systemctl", "ignore this receipt"))
        timeline = json.loads(summary)
        assert timeline["kind"] == "saved_change" and timeline["schema"] == 1 and timeline["baseline"] == 1
        observations = timeline["observations"]
        assert [row["boot"] for row in observations] == [1, 2, 3]
        assert [row["matches_candidate"]["running"] for row in observations] == [False, True, False]
        assert [row["matches_candidate"]["booted"] for row in observations] == [False, True, False]
        assert [row["running_matches_baseline"] for row in observations] == [None, False, True]
        assert [row["running_matches_previous_follow_up"] for row in observations] == [None, None, False]
        for index, row in enumerate(observations, 1):
            single = machine.succeed(as_alice(f"pikanix plan report --check {index} --json"))
            assert row["report"] == json.loads(single)
            assert row["matches_candidate"]["boot_entry"] is None
            targets = row["report"]["steps"][0]["finding"]
            assert targets["kind"] == "boot_targets" and targets["candidate"] is None, targets
            assert targets["booted_matches_running"] and targets["profile_matches_running"], targets
            assert row["critical_services_on_same_system"] and row["failed_services_on_same_system"]
            expected_states = {"inactive": 1, "running": 1} if index == 2 else {"running": 1}
            assert row["report"]["steps"][2]["finding"]["counts"] == expected_states
        machine.fail(as_alice("pikanix plan report --change 1 --from-store --json"))
        saved_change = machine.succeed(as_alice("pikanix plan report --change 1 --from-store"))
        assert machine.succeed(proposal_cmd) == proposal_preview
        assert saved_change.startswith(plain_report), saved_change
        original_pair, prior_pair = saved_change.split("Local declarations: check #2 -> check #3")
        assert "Local declarations: check #1 -> check #3" in original_pair, saved_change
        assert "Revision: match. Lock digest: match." in original_pair, saved_change
        assert "Revision: different. Lock digest: match." in prior_pair, saved_change
        assert "pikanix-monitor.service: changed unit, wantedBy" in prior_pair, saved_change
        assert machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json")) == saved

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
        uncertain = machine.fail(f"{cli} recovery 2>&1")
        assert lost in uncertain and "Prior outcome remains unverified" in uncertain and "--preview" not in uncertain, uncertain
        machine.fail(run)
  '';
}
