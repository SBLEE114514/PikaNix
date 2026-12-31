{ module, candidate }:
{
  name = "pikanix-activation";
  nodes.machine = import ./activation-guest.nix { inherit module candidate; };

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
        machine.fail("test -e /run/current-system/pikanix-declarations.json")
        machine.fail(as_alice(f"pikanix plan preview --from-store {baseline} {output}"))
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

    with subtest("a runtime preview cannot reserve authority, publish an instance or create a GC root"):
        before = machine.succeed(f"ls -lA {directory}")
        preview = prepare(17) + " --preview"
        machine.fail(as_alice(preview))
        machine.fail(preview + " --declarations")
        machine.fail(prepare(17) + " --declarations")
        report = machine.succeed(preview)
        assert "Preview only" in report and f"Candidate: {output}" in report, report
        assert f"Store comparison base: {baseline}" in report and "Added Store paths:" in report, report
        assert "Instance:" not in report and "Approve and activate" not in report and "Expires at" not in report, report
        assert machine.succeed(preview) == report
        assert "No recorded rollback source" in machine.succeed(f"{cli} recovery")
        assert before == machine.succeed(f"ls -lA {directory}")
        machine.succeed(f"test ! -e {directory}/journal.json")
        assert boot_targets() == targets and machine.succeed("readlink -e /run/current-system").strip() == baseline

    with subtest("one outstanding review, exact candidate and revocable instance"):
        machine.fail(as_alice(prepare(17)))
        first = review()
        pending = machine.fail(f"{cli} recovery 2>&1")
        assert "activation show" in pending and "--preview" not in pending, pending
        machine.fail(prepare(18) + " --preview")
        machine.fail(f"{cli} review {first} --declarations")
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

    with subtest("an unfinished tracked check still offers approval on its original system"):
        command = shlex.quote("pikanix plan track candidate.json")
        partial = machine.fail(as_alice(f"printf '%s\\n' yes yes no | timeout 90 script -qec {command} /dev/null"))
        assert "Check #2 saved" in partial and partial.count("Result: ") == 1 and "approval skipped" in partial, partial
        cap = "systemd.failed-services --version 1"
        explain = as_alice(f"pikanix policy explain 4 {cap}")
        approve = f"pikanix policy approve 4 {cap} --handoff 0"
        assert f"Approve: {approve}" in machine.succeed(explain)
        machine.succeed(as_alice("pikanix plan export 4 > pending.json"))
        machine.succeed(as_alice("pikanix plan export 3 > done.json"))
        show = as_alice("pikanix plan show pending.json")
        confirm = "--confirm 4@0=systemd.failed-services@1"
        assert confirm in machine.succeed(show)

    with subtest("an unused approval alone does not pin a new group"):
        empty = machine.fail(as_alice(f"printf '%s\\n' yes no no | timeout 90 script -qec {command} /dev/null"))
        assert "Check #3 saved" in empty and empty.count("approval skipped") == 2, empty
        unused = "pikanix policy approve 5 nixos.system-generations --version 1 --handoff 0"
        state_hash = as_alice("sha256sum .local/state/pikanix/tasks.json")
        machine.succeed(as_alice(unused))
        saved = machine.succeed(state_hash)
        machine.succeed(as_alice(unused))
        assert machine.succeed(state_hash) == saved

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
        for decision in ("ask", "allow"):
            if decision == "allow":
                machine.succeed(as_alice(f"pikanix policy set {cap} --decision allow"))
            saved = machine.succeed(state_hash)
            blocked = machine.succeed(explain)
            assert "different running system" in blocked and "plan report --check 2" in blocked, blocked
            assert "Approve:" not in blocked and "eligible" not in blocked, blocked
            exported = machine.succeed(show)
            assert "different running system" in exported and "Next:" not in exported and "--confirm" not in exported, exported
            stopped = machine.fail(as_alice(f"pikanix plan run pending.json {confirm} 2>&1"))
            assert "different running system" in stopped, stopped
            for op in ("resume", "verify"):
                command = shlex.quote(f"pikanix plan {op} 2")
                stale = machine.fail(as_alice(f"echo no | timeout 30 script -qec {command} /dev/null"))
                assert "different running system" in stale and "plan report --check 2" in stale, stale
                assert "Resume check" not in stale and "Type yes" not in stale, stale
            done = machine.succeed(as_alice("pikanix plan run done.json --confirm 3@0=nixos.system-generations@1"))
            assert "Already verified" in done, done
            if decision == "ask":
                assert "different running system" in machine.fail(as_alice(f"{approve} 2>&1"))
            assert machine.succeed(state_hash) == saved
        machine.succeed(as_alice(f"pikanix policy remove {cap}"))
        # The other step can go first on this system. Group 3 now belongs
        # here, even though its unused approval was on the previous system.
        machine.succeed(as_alice(f"pikanix policy approve 6 {cap} --handoff 0"))
        machine.succeed(as_alice(f"pikanix capability run 6 services {cap} --handoff 0"))
        machine.fail(as_alice(f"{cli} recovery"))
        before_recovery = machine.succeed(f"sha256sum {directory}/journal.json")
        options = machine.succeed(f"{cli} recovery")
        assert f"Runtime rollback of: {second}" in options and f"Recovery target: {baseline}" in options, options
        assert f"pikanix activation prepare-rollback {second} --action " in options and "--preview" in options, options
        assert "Approve and activate" not in options and "Instance:" not in options, options
        (proposed,) = re.findall(r"Review differences: (pikanix activation prepare-rollback [0-9a-f]{32} --action restore-runtime-[0-9]+ --preview)", options)
        assert "Preview only" in machine.succeed(proposed)
        assert machine.succeed(f"sha256sum {directory}/journal.json") == before_recovery
        # A revoked request is still a record. The next suggested action
        # name should be distinct and point to the same original trial.
        prepared = machine.succeed(f"{cli} prepare-rollback {second} --action restore-runtime-1")
        (withdraw,) = re.findall(r"Instance: ([a-f0-9]{32})\b", prepared)
        machine.succeed(f"{cli} revoke {withdraw}")
        next_options = machine.succeed(f"{cli} recovery")
        assert f"prepare-rollback {second} --action restore-runtime-2 --preview" in next_options, next_options
        live = checks("verify --live 1")
        assert "Running: match" in live and "Running vs baseline: different" in live, live

    with subtest("the original approval cannot authorize a rollback"):
        machine.fail(f"{cli} rollback {second} --candidate {baseline}")
        saved = machine.succeed(f"sha256sum {directory}/journal.json")
        plan = machine.succeed(f"{cli} prepare-rollback {second} --action restore --preview --all")
        assert f"Runtime rollback of: {second}" in plan and f"Candidate: {baseline}" in plan, plan
        assert "Preview only" in plan and "Instance:" not in plan and "application data" in plan, plan
        assert machine.succeed(f"sha256sum {directory}/journal.json") == saved
        machine.fail(f"{cli} prepare-rollback {second} --action trial --preview")
        assert machine.succeed("readlink -e /run/current-system").strip() == output
        report = machine.succeed(f"{cli} prepare-rollback {second} --action restore")
        (rollback,) = re.findall(r"Instance: ([a-f0-9]{32})\b", report)
        assert f"Candidate: {baseline}" in report and rollback != second, report
        machine.fail(f"{cli} test {rollback} --candidate {baseline}")
        machine.fail(f"{cli} rollback {rollback} --candidate {output}")
        undo = f"{cli} rollback {rollback} --candidate {baseline}"
        assert "Phase: Succeeded" in machine.succeed(undo)
        machine.fail(undo)
        ready()
        assert f"Approve: {approve}" in machine.succeed(explain)
        assert confirm in machine.succeed(show)
        saved = machine.succeed(state_hash)
        again = machine.succeed(as_alice("echo no | timeout 30 script -qec 'pikanix plan verify 2' /dev/null"))
        assert "Resume check #2?" in again and "Check unchanged." in again, again
        assert "different running system" in machine.fail(as_alice(f"{unused} 2>&1"))
        assert machine.succeed(state_hash) == saved
        assert boot_targets() == targets
        machine.fail("test -e /etc/pikanix-trial")
        restored = checks("verify --recovery 1")
        history = machine.succeed(as_alice("pikanix plan report --change 1"))
        assert "Check #4 Live   Boot 1" in history and "Check #5 Recovery check   Boot 1" in history, history
        assert "Running vs previous: different" in history and "Running vs baseline: match" in history, history
        code, incomplete = machine.execute(as_alice("pikanix plan report --change 1 --from-store 2>&1"))
        assert code == 1 and "Check #5 Recovery check" in incomplete and "System declarations unknown" in incomplete, incomplete
        assert "Running vs baseline: match" in restored, restored
        assert "Running: different" in restored, restored
        assert "No recorded rollback source" in machine.succeed(f"{cli} recovery")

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
        blocked = machine.fail(f"{cli} recovery 2>&1")
        assert "activation show" in blocked and "Do not replay" in blocked and "--preview" not in blocked, blocked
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
        assert "different boot" in machine.fail(explain + " 2>&1")
        assert "different boot" in machine.succeed(show)
        assert machine.succeed("readlink /run/current-system").strip() == baseline
        machine.fail(f"{cli} acknowledge {lost} --running {baseline}")
        evidence = machine.succeed(f"{cli} reconcile {lost}")
        assert "Exit unknown" in evidence and f"First observation: {output}" in evidence
        assert f"Running when checked: {baseline}" in evidence and before.strip() in evidence
        acknowledged = machine.succeed(f"{cli} acknowledge {lost} --running {baseline}")
        assert "Exit unknown" in acknowledged and "acknowledged" in acknowledged, acknowledged
        uncertain = machine.fail(f"{cli} recovery 2>&1")
        assert lost in uncertain and "Prior outcome remains unverified" in uncertain and "--preview" not in uncertain, uncertain
        machine.fail(run)
        machine.fail(prepare(18))
        after = checks("verify 1")
        assert "Different boot" in after and "Running vs baseline: match" in after, after
        saved = machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json"))
        checks("verify 1")
        assert machine.succeed(as_alice("sha256sum .local/state/pikanix/tasks.json")) == saved
  '';
}
