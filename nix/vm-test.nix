{ module }:
{
  name = "pikanix-executor";
  nodes.machine = { pkgs, ... }: {
    imports = [ module ];
    # The VM's closure exporter follows .drv outputs. Make the dependency
    # explicit for this fixture even in an empty store. The guest starts
    # its own build with the cached output unregistered below.
    virtualisation.additionalPaths = [ (pkgs.callPackage ./probe.nix { }) ];
    virtualisation.writableStore = true;
    virtualisation.writableStoreUseTmpfs = false;
    # Only the link farm is declared. Its executable output is a dependency.
    environment.systemPackages = [
      (pkgs.runCommand "origin-test-links" {
        target = pkgs.writeShellScript "origin-indirect" "touch /run/user/1000/origin-was-run";
      } ''
        mkdir -p "$out/bin"
        ln -s "$target" "$out/bin/origin-indirect"
      '')
    ];
    services.pikanix = {
      enable = true;
      readers = [
        1000
        1001
      ];
      builders = [ 1000 ];
      generationReaders = [ 1000 ];
      serviceReaders = [ 1000 ];
      programOriginReaders = [ 1000 ];
      originPrograms = [ "pikanix" "origin-missing" "origin-indirect" ];
      declarations.enable = true;
      criticalServiceReaders = [ 1000 ];
      criticalServices = [
        "systemd-journald.service"
        "pikanix-broken.service"
        "pikanix-missing.service"
        "pikanix-masked.service"
        "pikanix-once.service"
      ];
      spaceReaders = [ 1000 ];
      restartUsers = [ 1000 ];
      restartUnit = "demo.service";
    };
    # Start these units only in the final subtests.
    systemd.services.pikanix-broken = {
      description = "pikanix-private-description";
      serviceConfig = {
        Type = "oneshot";
        ExecStart = "${pkgs.coreutils}/bin/false";
      };
    };
    systemd.services.pikanix-once = {
      serviceConfig = {
        Type = "oneshot";
        ExecStart = "${pkgs.coreutils}/bin/true";
        RemainAfterExit = true;
      };
    };
    systemd.user.services.demo = {
      description = "Disposable user restart target";
      serviceConfig = {
        Type = "exec";
        ExecStart = "${pkgs.coreutils}/bin/sleep infinity";
      };
    };
    users.users = {
      alice = {
        uid = 1000;
        isNormalUser = true;
        linger = true;
      };
      bob = {
        uid = 1001;
        isNormalUser = true;
        linger = true;
      };
    };
  };

  testScript = ''
    import json
    import re
    import shlex
    from datetime import timedelta

    def user(name: str, cmd: str) -> str:
        uid = {"alice": 1000, "bob": 1001}[name]
        return f"su - {name} -c " + shlex.quote(f"export XDG_RUNTIME_DIR=/run/user/{uid}; " + cmd)

    def alice(cmd: str) -> str:
        return machine.succeed(user("alice", "pikanix " + cmd)).strip()

    def start_request(unit: str, cmd: str) -> None:
        machine.succeed(user("alice", f"systemd-run --user --quiet --unit={unit} "
                             f"--property=StandardError=file:/run/user/1000/{unit}.log "
                             f"/run/current-system/sw/bin/pikanix {cmd}"))

    def expect_rejection(unit: str, reason: str) -> None:
        machine.wait_until_succeeds(
            user("alice", f"systemctl --user is-failed --quiet {unit}.service"),
            timeout=timedelta(seconds=20),
        )
        machine.succeed(f"grep -Fq {shlex.quote(reason)} /run/user/1000/{unit}.log")
        machine.succeed(user("alice", f"systemctl --user reset-failed {unit}.service"))

    def ready() -> None:
        machine.wait_for_unit("multi-user.target")
        for name, uid in [("alice", 1000), ("bob", 1001)]:
            machine.wait_for_unit(f"user@{uid}.service")
            machine.wait_for_unit("pikanix-executor.service", user=name)
            machine.wait_for_file(f"/run/user/{uid}/pikanix-executor.sock")

    machine.start(allow_reboot=True)
    ready()
    create = "task create --goal check --constraint local --acceptance verified --scope "
    inspect = "nixos.current-system --version 1 --handoff 0"
    probe = "nix.build-probe --version 1 --handoff 0"
    socket = "/run/user/1000/pikanix-executor.sock"

    with subtest("readiness separates registration, installed policy, manual rules and a live executor"):
        def overview(cmd: str, name: str = "alice") -> str:
            return machine.succeed(user(name, 'XDG_STATE_HOME="$HOME/status-only" pikanix ' + cmd))

        report = overview("status --all --ping")
        assert "Executor replied" in report and "NixOS permits 8 of 11" in report, report
        assert "pikanix plan check --reuse\n" in report, report
        assert "nix.build-probe@1" in report and "pikanix env try" not in report, report
        # The old configuration grants no permission for the new yq-go trial.
        assert "nix.try-yq-go@1" in report and "tryYqGoUsers" in report, report
        assert re.search(r"nix\.try-yq-go@1\s+no\s+", report), report
        assert "pikanix-broken.service" not in report and "demo.service" not in report, report
        ready_preview = overview("plan check --preview")
        assert "3 new owner tasks" in ready_preview and ready_preview.count("NixOS: yes   Manual: ask") == 3, ready_preview
        machine.succeed(user("alice", 'test ! -e "$HOME/status-only"'))
        limited = overview("status --ping", "bob")
        assert "NixOS permits 1 of 11" in limited, limited
        assert "pikanix plan check --reuse nixos.current-system@1" in limited, limited
        bob_all = overview("status --all", "bob")
        assert re.search(r"nix\.try-yq-go@1\s+no\s+", bob_all), bob_all
        limited_preview = overview("plan check --preview --reuse", "bob")
        assert limited_preview.count("NixOS: no") == 3 and "3 new owner tasks" in limited_preview, limited_preview
        machine.succeed(user("bob", 'test ! -e "$HOME/status-only"'))
        deny = "policy set nix.store-space --version 1 --decision deny"
        overview(deny + " --agent pika")
        assert "pikanix plan check --reuse\n" in overview("status")
        overview(deny)
        partial = overview("status")
        assert "pikanix plan check --reuse nixos.system-generations@1 systemd.failed-services@1\n" in partial, partial
        assert "1 deny" in partial and "nix.store-space" not in partial, partial
        assert "NixOS: yes   Manual: deny" in overview("plan check --preview nix.store-space@1")

    with subtest("local tasks stay available when the executor is stopped"):
        machine.succeed(user("alice", "systemctl --user stop pikanix-executor.service"))
        machine.fail(user("alice", "systemctl --user is-active --quiet pikanix-executor.service"))
        assert "Executor replied" not in alice("status")
        code, report = machine.execute(user("alice", "pikanix status --ping 2>&1"))
        assert code == 1 and "response not confirmed" in report and "plan check --reuse" not in report, report
        machine.succeed(user("alice", "test ! -e .local/state/pikanix/tasks.json"))
        task = alice(create + "nixos:current-system")
        machine.fail(user("alice", f"pikanix capability run {task} read {inspect}"))
        assert "Status: Created" in alice(f"task show {task}")
        machine.succeed(user("alice", "systemctl --user start pikanix-executor.service"))
        ready()

    with subtest("default ask is scoped to the current task and handoff"):
        read = "nixos.current-system --version 1"
        assert "Authorization: approval required" in alice(f"policy explain {task} {read}")
        code, error = machine.execute(user("alice", f"pikanix capability run {task} read {inspect} 2>&1"))
        assert code != 0 and "task approval required" in error
        machine.fail(user("alice", f"pikanix action show {task} read"))
        alice(f"policy approve {task} {inspect}")
        assert "Task approval: current" in alice(f"policy explain {task} {read}")
        other = alice(create + "nixos:current-system")
        machine.fail(user("alice", f"pikanix capability run {other} read {inspect}"))
        alice(f"policy approve {other} {inspect}")
        alice(f"task handoff {other} --after 0 --to pika")
        machine.fail(user("alice", f"pikanix policy approve {other} {inspect}"))
        machine.fail(user("alice", f"pikanix capability run {other} read {read} --handoff 1"))

    with subtest("two readers with private state and independent task IDs"):
        current = machine.succeed("readlink /run/current-system").strip()
        assert "Verified" in alice(f"capability run {task} read {inspect}")
        assert current in alice(f"artifact show {task} result.read")
        machine.fail(user("bob", f"pikanix task show {task}"))
        tasks_file = "/home/alice/.local/state/pikanix/tasks.json"
        for path in (tasks_file, socket):
            assert machine.succeed(f"stat -c '%u:%a' {path}").strip() == "1000:600"
        machine.fail(user("bob", f"test -r {tasks_file}"))
        machine.fail(user("bob", f"test -w {socket}"))
        reader = machine.succeed(user("bob", "pikanix " + create + "nixos:current-system")).strip()
        assert reader == task
        machine.succeed(user("bob", f"pikanix policy set {read} --decision allow"))
        assert "Verified" in machine.succeed(user("bob", f"pikanix capability run {reader} read {inspect}"))
        assert "Owner: 1001" in machine.succeed(user("bob", f"pikanix task show {reader}"))
        machine.fail(user("alice", f"pikanix capability run {task} wrong {probe}"))
        alice(f"task complete {task} --through read --evidence inspected")

    with subtest("only Pika is built in and sessions grant no authority"):
        assert alice("agent list").split() == ["pika", "Pika", "Agent", "default"]
        assert "Backend: none" in alice("agent show pika")
        sid = alice("session create")
        machine.fail(user("bob", f"pikanix session show {sid}"))
        linked = alice(create + f"nixos:current-system --agent pika --session {sid}")
        alice(f"session close {sid}")
        alice(f"policy set {read} --decision allow --agent pika")
        alice(f"policy set {read} --decision deny")
        assert "User decision: deny" in alice(f"policy explain {linked} {read}")
        machine.fail(user("alice", f"pikanix policy approve {linked} {inspect}"))
        machine.fail(user("alice", f"pikanix capability run {linked} read {inspect}"))
        alice(f"policy remove {read}")
        assert "Verified" in alice(f"capability run {linked} read {inspect}")
        alice(f"task handoff {linked} --after 0")
        machine.fail(user("alice", f"pikanix capability run {linked} read {inspect}"))
        assert "Agent: none" in alice(f"task show {linked}")
        assert "User decision: ask" in alice(f"policy explain {linked} {read}")
        alice(f"policy set {read} --decision allow")
        assert "Recorded" in alice(f"capability run {linked} read nixos.current-system --version 1 --handoff 1")
        bob_sid = machine.succeed(user("bob", "pikanix session create")).strip()
        assert bob_sid == sid
        assert "Tasks: none" in machine.succeed(user("bob", f"pikanix session show {bob_sid}"))

    with subtest("queued requests cannot outlive policy changes or their dispatch window"):
        queued = alice(create + "nixos:current-system")
        request = f"capability run {queued} read {inspect}"
        signal = "systemctl --user kill --kill-whom=main pikanix-executor.service"
        for unit, expire in [("pikanix-stale", False), ("pikanix-queued", True)]:
            machine.succeed(user("alice", signal + " --signal=STOP"))
            try:
                start_request(unit, request)
                machine.wait_until_succeeds(
                    f"ss -xlnH | awk -v path={socket} "
                    "'$5 == path && $3 > 0 { queued = 1 } END { exit !queued }'",
                    timeout=timedelta(seconds=20),
                )
                if expire:
                    machine.succeed("sleep 6")
                else:
                    alice(f"policy set {read} --decision deny")
                    alice(f"policy set {read} --decision allow")
            finally:
                machine.succeed(user("alice", signal + " --signal=CONT"))
            expect_rejection(unit, "expired in queue" if expire else "executor declined")
            assert "Status: Created" in alice(f"task show {queued}")
            machine.fail(user("alice", f"pikanix action show {queued} read"))
        assert "Verified" in alice(request)

    with subtest("separate build allowlist and a real fixed local derivation"):
        # The guest's registration may include cached derivation outputs with
        # no deriver. Start this test cold in the guest's disposable overlay.
        recipe = json.loads(machine.succeed("cat /etc/pikanix/policy.json"))["buildProbe"]
        drv = recipe["derivation"]
        output = recipe["output"]
        assert re.fullmatch(r"/nix/store/[a-z0-9]{32}-pikanix-probe-v1\.drv", drv)
        assert re.fullmatch(r"/nix/store/[a-z0-9]{32}-pikanix-probe-v1", output)
        assert machine.succeed(f"nix-store --query --outputs {drv}").strip() == output
        if machine.execute(f"nix-store --check-validity {output}")[0] == 0:
            machine.succeed(f"nix-store --delete {output}")
        machine.fail(f"nix-store --check-validity {output}")
        bob = machine.succeed(user("bob", "pikanix " + create +
                                   f"nix:probe --agent pika --session {bob_sid}")).strip()
        build_rule = "nix.build-probe --version 1"
        machine.fail(user("bob", f"pikanix policy approve {bob} {probe}"))
        machine.succeed(user("bob", f"pikanix policy set {build_rule} --decision allow"))
        assert "System: blocked" in machine.succeed(user("bob", f"pikanix policy explain {bob} {build_rule}"))
        machine.fail(user("bob", f"pikanix capability run {bob} build {probe}"))
        assert "Status: Created" in machine.succeed(user("bob", f"pikanix task show {bob}"))
        machine.fail(f"nix-store --check-validity {output}")
        alice(f"policy set {build_rule} --decision allow")
        build = alice(create + "nix:probe")
        assert "Verified" in alice(f"capability run {build} build {probe}")
        assert output in alice(f"artifact show {build} result.build")
        assert machine.succeed(f"nix-store --query --deriver {output}").strip() == drv
        assert machine.succeed("readlink /run/current-system").strip() == current

    with subtest("daemon outage cannot be repaired by replay or an owner receipt"):
        machine.succeed(f"nix-store --delete {output}")
        lost = alice(create + "nix:probe")
        machine.succeed("systemctl stop nix-daemon.socket nix-daemon.service")
        machine.fail(user("alice", f"pikanix capability run {lost} uncertain {probe}"))
        assert "Status: NeedsReview" in alice(f"task show {lost}")
        machine.succeed("systemctl start nix-daemon.socket")
        machine.fail(user("alice", f"pikanix capability run {lost} uncertain {probe}"))
        machine.fail(user("alice", f"pikanix action receipt {lost} uncertain --attempt 1 "
                                   "--outcome succeeded --evidence manual"))
        alice(f"task handoff {lost} --after 0")
        alice(f"policy remove {build_rule}")
        check = f"capability reconcile {lost} uncertain nix.build-probe --version 1"
        instructions = alice(f"task show {lost}")
        review = f"pikanix policy explain {lost} nix.build-probe --version 1"
        assert review in instructions and f"pikanix {check} --handoff 1" in instructions, instructions
        assert instructions.index(review) < instructions.index(check), instructions
        approval = f"policy approve {lost} {build_rule} --handoff 1"
        assert f"Approve: pikanix {approval}" in alice(f"policy explain {lost} {build_rule}")
        before = machine.succeed(f"sha256sum {tasks_file}")
        code, message = machine.execute(user("alice", f"pikanix {check} --handoff 1 2>&1"))
        assert code == 1 and "task approval required" in message, message
        assert before == machine.succeed(f"sha256sum {tasks_file}")
        alice(approval)
        machine.fail(user("alice", f"pikanix {check} --handoff 1"))
        machine.fail(f"nix-store --check-validity {output}")
        assert "Status: NeedsReview" in alice(f"task show {lost}")
        alice(f"policy set {build_rule} --decision allow")

    with subtest("revocation fences a running build even when Nix finishes the job"):
        held = alice(create + "nix:probe")
        # Pause only the guest daemon. Wait for the actual client instead of
        # racing the fixed probe, which normally finishes almost immediately.
        machine.succeed("systemctl start nix-daemon.service")
        machine.succeed("systemctl kill --kill-whom=main --signal=STOP nix-daemon.service")
        try:
            start_request("pikanix-inflight", f"capability run {held} inflight {probe}")
            machine.wait_until_succeeds(
                f"pgrep -u 1000 -f '[/]sw/bin/nix-store --realise {re.escape(drv)}$'",
                timeout=timedelta(seconds=20),
            )
            assert "Status: NeedsReview" in alice(f"task show {held}")
            alice(f"task revoke {held} --after 0")
        finally:
            machine.succeed("systemctl kill --kill-whom=main --signal=CONT nix-daemon.service")
        expect_rejection("pikanix-inflight", "executor declined")
        assert machine.succeed(f"nix-store --query --deriver {output}").strip() == drv
        assert "Status: Paused" in alice(f"task show {held}")
        assert "Receipt: none" in alice(f"action show {held} inflight")
        machine.fail(user("alice", f"pikanix artifact show {held} result.inflight"))

    with subtest("changing and restoring a rule fences a running build"):
        transient = alice(create + "nix:probe")
        machine.succeed("systemctl kill --kill-whom=main --signal=STOP nix-daemon.service")
        try:
            start_request("pikanix-changed", f"capability run {transient} changed {probe}")
            machine.wait_until_succeeds(
                f"pgrep -u 1000 -f '[/]sw/bin/nix-store --realise {re.escape(drv)}$'",
                timeout=timedelta(seconds=20),
            )
            alice(f"policy set {build_rule} --decision deny")
            alice(f"policy set {build_rule} --decision allow")
        finally:
            machine.succeed("systemctl kill --kill-whom=main --signal=CONT nix-daemon.service")
        expect_rejection("pikanix-changed", "executor declined")
        assert "Receipt: none" in alice(f"action show {transient} changed")
        machine.fail(user("alice", f"pikanix artifact show {transient} result.changed"))
        alice(f"task cancel {transient}")

    with subtest("later evidence cannot turn an unknown receipt into success"):
        # A different task has now produced verifiable evidence.
        alice(f"task handoff {lost} --after 1 --to pika")
        result = alice(f"{check} --handoff 2")
        assert "Reconciled" in result
        history = alice(f"action show {lost} uncertain")
        assert "Receipt: Unknown" in history and "Verification: Succeeded" in history
        assert "Attempt 2" not in history

    with subtest("reboot, committed operation deduplication and task revocation"):
        boot = machine.succeed("cat /proc/sys/kernel/random/boot_id")
        machine.reboot()
        ready()
        assert machine.succeed("cat /proc/sys/kernel/random/boot_id") != boot
        assert "Status: Completed" in alice(f"task show {task}")
        assert "Agent: pika" in alice(f"task show {lost}")
        info = alice(f"session show {sid}")
        assert "Status: Closed" in info and f"Tasks: {linked}" in info
        alice(f"session reopen {sid}")
        assert "Handoff: 1" in alice(f"task show {linked}")
        assert "Attempt 2" not in alice(f"action show {linked} read")
        machine.succeed("systemctl stop nix-daemon.socket nix-daemon.service")
        assert "Recorded" in alice(f"capability run {build} build {probe}")
        machine.succeed("systemctl start nix-daemon.socket")
        assert "Status: Paused" in alice(f"task show {held}")
        recover = f"capability reconcile {held} inflight nix.build-probe --version 1"
        machine.fail(user("alice", f"pikanix {recover} --handoff 1"))
        alice(f"task resume {held} --after 1")
        machine.fail(user("alice", f"pikanix {recover} --handoff 1"))
        assert "Reconciled" in alice(f"{recover} --handoff 2")
        assert output in alice(f"artifact show {held} result.inflight")
        history = alice(f"action show {held} inflight")
        assert "Receipt: Unknown" in history and "Verification: Succeeded" in history
        assert "Attempt 2" not in history
        machine.fail(user("alice", f"pikanix capability run {held} stale {probe}"))
        alice(f"task cancel {held}")
        assert "Status: Cancelled" in alice(f"task show {held}")

    def diagnostic(capability: str) -> str:
        scope = capability.replace(".", ":")
        args = f"{capability} --version 1 --handoff 0"
        critical = capability == "systemd.critical-services"
        approval = args + (f" --baseline {shlex.quote(current)}" if critical else "")
        # Bob's existing current-system permission covers none of these reads.
        denied = machine.succeed(user("bob", "pikanix " + create + scope + " --read-only")).strip()
        machine.fail(user("bob", f"pikanix policy approve {denied} {approval}"))
        machine.fail(user("bob", f"pikanix capability run {denied} inspect {args}"))
        task_id = alice(create + scope + " --read-only")
        if critical:
            review = alice(f"policy explain {task_id} {capability} --version 1")
            assert "Configured system services: pikanix-broken.service, pikanix-masked.service" in review, review
            (command,) = re.findall(r"^Approve: (.+)$", review, re.MULTILINE)
            assert shlex.split(command) == shlex.split(f"pikanix policy approve {task_id} {approval}"), review
            machine.fail(user("alice", f"pikanix policy approve {task_id} {capability} --version 1 --handoff 0"))
        alice(f"policy approve {task_id} {approval}")
        report = alice(f"capability run {task_id} inspect {args}")
        assert "Verified" in report, report
        return report

    with subtest("generation checks keep running, booted and next boot separate"):
        generations = diagnostic("nixos.system-generations")
        assert f"running={current}" in generations, generations
        code, booted = machine.execute("readlink /run/booted-system")
        expected = booted.strip() if code == 0 else "unknown"
        assert f"booted: {expected}" in generations, generations
        code, profile = machine.execute("readlink -e /nix/var/nix/profiles/system")
        if code == 0:
            assert "system profile: generation " in generations and f", {profile.strip()} (" in generations, generations
        else:
            assert "system profile: unknown" in generations, generations
        assert "next boot: unknown" in generations, generations

    with subtest("diagnosis names a failed system service without restarting it"):
        # Leave a v10 store with no change to the diagnostic grants.
        alice("policy set nix.try-yq-go --version 1 --decision deny")
        alice("policy remove nix.try-yq-go --version 1")
        machine.fail("systemctl start pikanix-broken.service")
        try:
            machine.succeed("systemctl is-failed --quiet pikanix-broken.service")
            failures = diagnostic("systemd.failed-services")
            exited = machine.succeed("systemctl show pikanix-broken.service --timestamp=unix -p ExecMainExitTimestamp --value").strip()
            assert exited.startswith("@") and int(exited[1:]) > 0, exited
            assert f"pikanix-broken.service: exit-code NRestarts=0 ExecMainExitTimestamp={exited}" in failures, failures
            assert json.loads(machine.succeed(f"cat {tasks_file}"))["version"] == 11
            backup = tasks_file.removesuffix(".json") + ".v10.json.bak"
            assert json.loads(machine.succeed(f"cat {backup}"))["version"] == 10
            assert "pikanix-private-description" not in failures
            machine.succeed("systemctl is-failed --quiet pikanix-broken.service")
        finally:
            machine.succeed("systemctl reset-failed pikanix-broken.service")

    with subtest("a separate reader sees the exact critical states without starting any service"):
        machine.succeed("systemctl mask --runtime pikanix-masked.service")
        machine.succeed("systemctl start pikanix-once.service")
        observed = diagnostic("systemd.critical-services")
        for service, expected_state in [
            ("systemd-journald", "running"),
            ("pikanix-once", "exited"),
            ("pikanix-missing", "missing"),
            ("pikanix-masked", "masked"),
            ("pikanix-broken", "inactive"),
        ]:
            assert f"{service}.service: {expected_state}" in observed, observed
        assert "pikanix-private-description" not in observed and "Application health unverified" in observed
        machine.fail("systemctl is-active --quiet pikanix-broken.service")
        machine.fail("systemctl start pikanix-broken.service")
        try:
            failed = diagnostic("systemd.critical-services")
            assert "pikanix-broken.service: failed" in failed and "pikanix-private-description" not in failed, failed
            machine.succeed("systemctl is-failed --quiet pikanix-broken.service")
        finally:
            machine.succeed("systemctl reset-failed pikanix-broken.service")

    with subtest("space diagnosis distinguishes available and reclaimable space"):
        space = diagnostic("nix.store-space")
        targets = machine.succeed("readlink /run/booted-system /run/current-system").splitlines()
        assert len(targets) == 2 and f"gc_roots={len(set(targets))} | reclaimable=unknown" in space, space
        assert json.loads(machine.succeed(f"cat {tasks_file}"))["version"] == 12
        backup = tasks_file.removesuffix(".json") + ".v11.json.bak"
        assert json.loads(machine.succeed(f"cat {backup}"))["version"] == 11
        private = "/nix/var/nix/gcroots/test-private"
        machine.succeed(f"mkdir -m 0700 {private}")
        assert "gc_roots=unknown" in diagnostic("nix.store-space")
        machine.succeed(f"rmdir {private}")
        stale = "/nix/var/nix/gcroots/auto/test-dangling"
        machine.succeed(f"mkdir -p /nix/var/nix/gcroots/auto && ln -s /missing-target {stale}")
        assert "gc_roots=unknown" in diagnostic("nix.store-space")
        machine.succeed(f"test -L {stale}")
        assert re.search(r"Filesystem / total=[0-9]+ B available=[0-9]+ B", space), space
        assert "Filesystem /nix/store" in space and "reclaimable=unknown" in space, space

    with subtest("program origin binds the full selection and checks direct outputs without running them"):
        manifest = f"{current}/pikanix-declarations.json"
        policy = json.loads(machine.succeed("cat /etc/pikanix/policy.json"))
        assert policy["programOrigin"]["declarationsSha256"] == machine.succeed(f"sha256sum {manifest}").split()[0]
        origin = "nixos.program-origin --version 1"
        names = "origin-indirect,origin-missing,pikanix"
        reviewed = shlex.quote(f"{current} | programs={names}")
        create_origin = create + "nixos:program-origin --read-only"
        denied = machine.succeed(user("bob", "pikanix " + create_origin)).strip()
        machine.fail(user("bob", f"pikanix policy approve {denied} {origin} --handoff 0 --baseline {reviewed}"))
        machine.fail(user("bob", f"pikanix capability run {denied} origin {origin} --handoff 0"))
        machine.fail(user("alice", f"pikanix policy set {origin} --decision allow"))
        task_id = alice(create_origin)
        review = alice(f"policy explain {task_id} {origin}")
        approve = f"policy approve {task_id} {origin} --handoff 0"
        assert f"Configured programs: {names}" in review and f"Running system: {current}" in review, review
        assert f"Approve: pikanix {approve} --baseline {reviewed}" in review, review
        run = f"capability run {task_id} origin {origin}"
        machine.fail(user("alice", f"pikanix {run} --handoff 0"))
        machine.fail(user("alice", "pikanix " + approve))
        machine.fail(user("alice", f"pikanix {approve} --baseline '{current} | programs=pikanix'"))
        previous = machine.succeed(f"cat {tasks_file}")
        assert json.loads(previous)["version"] == 12
        alice(f"{approve} --baseline {reviewed}")
        assert json.loads(machine.succeed(f"cat {tasks_file}"))["version"] == 13
        assert machine.succeed(f"cat {tasks_file.removesuffix('.json')}.v12.json.bak") == previous
        report = alice(f"{run} --handoff 0")
        direct = machine.succeed(f"readlink -f {current}/sw/bin/pikanix").strip().removesuffix("/bin/pikanix")
        indirect = machine.succeed(f"readlink -f {current}/sw/bin/origin-indirect").strip()
        assert f"pikanix: output={direct} listed=yes" in report, report
        assert f"origin-indirect: output={indirect} listed=no" in report, report
        assert "origin-missing: output=unknown listed=unknown" in report, report
        machine.succeed("test ! -e /run/user/1000/origin-was-run")
        assert "Recorded" in alice(f"{run} --handoff 0")
        # A valid file on a different mount or a different digest must
        # leave the known output intact without claiming membership.
        target = machine.succeed("readlink -f /etc/pikanix/policy.json").strip()
        policy["programOrigin"]["declarationsSha256"] = "0" * 64
        machine.succeed(f"printf '%s' {shlex.quote(json.dumps(policy))} >/run/wrong-hash && chmod 0444 /run/wrong-hash")
        machine.succeed(f"install -m 0444 {manifest} /run/same-bytes")
        for action, destination in [("wrong-hash", target), ("same-bytes", manifest)]:
            machine.succeed(f"mount --bind /run/{action} {destination}")
            try:
                machine.succeed(user("alice", "systemctl --user restart pikanix-executor.service"))
                ready()
                result = alice(f"capability run {task_id} {action} {origin} --handoff 0")
                assert f"pikanix: output={direct} listed=unknown" in result, result
            finally:
                machine.succeed(f"umount {destination}")
                machine.succeed(user("alice", "systemctl --user restart pikanix-executor.service"))
                ready()
        alice(f"task handoff {task_id} --after 0")
        machine.fail(user("alice", f"pikanix {run} --handoff 1"))
        assert f"pikanix: output={direct} listed=yes" in alice(f"action show {task_id} origin")

    def check_health(answers: str, reuse: bool = False, incomplete: bool = False) -> str:
        # The CLI requires both input and output to be terminals for approvals.
        flags = "--reuse " if reuse else ""
        cmd = f"pikanix plan check {flags}systemd.failed-services@1 nixos.system-generations@1"
        terminal = f"printf '%s\\n' {answers} | timeout 30 script -qec {shlex.quote(cmd)} /dev/null"
        status, transcript = machine.execute(user("alice", terminal))
        assert (status != 0) == incomplete, transcript
        return transcript

    with subtest("resume only pending reads and compare two saved checks offline"):
        assert "No saved checks" in alice("plan history")
        machine.fail("systemctl start pikanix-broken.service")
        try:
            partial = check_health("yes no", incomplete=True)
            assert "approval skipped" in partial and "pikanix-broken.service: exit-code" in partial, partial
            assert "Saved findings for check #1" in partial and "Boot targets: unknown" in partial, partial
            assert "Failed system services: 1 at first observation" in partial, partial
            assert "1/2 verified   1 pending" in alice("plan history")
            saved_report = json.loads(alice("plan report --last --json"))
            assert saved_report["schema"] == 1 and saved_report["progress"]["pending"] == 1, saved_report
            assert saved_report["steps"][1]["finding"]["kind"] == "unverified", saved_report
            (first,) = re.findall(r"action show (\d+) services", partial)
            original = alice(f"action show {first} services")
            assert original.count("Attempt ") == 1, original
        finally:
            machine.succeed("systemctl reset-failed pikanix-broken.service")

        # The service state has changed. Reusing the group must preserve its first observation.
        resumed = check_health("yes yes", reuse=True)
        pending = resumed.split("Resuming check #1", 1)[1]
        assert pending.count("Result: ") == 1 and "nixos.system-generations@1" in pending, resumed
        for view in (pending, alice("status")):
            assert "Failed system services: 1 at first observation" in view and "Next boot unverified" in view, view
        assert alice(f"action show {first} services") == original
        assert "2/2 verified" in alice("plan history")
        local = alice("plan report --check 1 --json")
        assert "/nix/store/" not in local and "pikanix-broken" not in local, local
        completed = json.loads(local)
        assert completed["progress"]["verified"] == 2, completed
        assert completed["steps"][0] == saved_report["steps"][0], completed
        fresh = check_health("yes yes")
        assert "Failed system services: 0 at first observation" in fresh, fresh
        assert json.loads(alice("plan report --last --json"))["steps"][0]["finding"]["total"] == 0
        assert completed["steps"][0]["finding"]["total"] == 1
        (second,) = re.findall(r"action show (\d+) services", fresh)
        assert second != first

        snapshot = machine.succeed(f"sha256sum {tasks_file}")
        history = alice("plan history")
        assert re.findall(r"Check #(\d+)", history) == ["2", "1"], history
        assert history.count("2/2 verified") == 2, history
        assert "pikanix-broken.service: exit-code" in alice("plan report --check 1")
        latest = alice("plan report --last")
        assert latest == alice("plan report --check 2") and "pikanix-broken.service" not in latest, latest
        diff = alice("plan diff --last")
        assert diff == alice("plan diff 1 2") and f"Running: {current} -> {current}" in diff, diff
        assert re.search(r"No longer listed as failed: .*pikanix-broken\.service", diff), diff
        comparison = alice(f"action compare {first} {second}")
        assert "No longer listed: pikanix-broken.service (exit-code)" in comparison, comparison
        assert machine.succeed(f"sha256sum {tasks_file}") == snapshot

    with subtest("a workflow reuses only the reviewed checks and never duplicates a verified observation"):
        saved = machine.succeed(f"sha256sum {tasks_file}")
        alice("workflow register health@1 --from-check 1")
        assert "workflow check health@1" in alice("workflow show health@1")
        catalog = machine.succeed(user("alice", "cat .local/state/pikanix/workflows.json"))
        assert "pikanix-broken" not in catalog and "/nix/store/" not in catalog, catalog
        machine.fail(user("alice", "pikanix workflow check health@1"))
        assert machine.succeed(f"sha256sum {tasks_file}") == saved
        command = "timeout 30 script -qec 'pikanix workflow check health@1' /dev/null"
        code, partial = machine.execute(user("alice", f"printf '%s\\n' yes yes no | {command}"))
        assert code == 1 and "Check #3 saved" in partial and "approval skipped" in partial, partial
        assert partial.count("Approve this task on ") == 2, partial
        (verified,) = re.findall(r"action show (\d+) services", partial)
        receipt = alice(f"action show {verified} services")
        assert "health@1 [1/2]" in alice(f"task show {verified}")
        resumed = machine.succeed(user("alice", f"printf '%s\\n' yes yes | {command}"))
        assert "Resuming check #3" in resumed and "Saved findings for check #3" in resumed, resumed
        pending = resumed.split("Resuming check #3", 1)[1]
        assert pending.count("Approve this task on ") == 1, resumed
        assert pending.count("Result: ") == 1 and "nixos.system-generations@1" in pending, resumed
        assert alice(f"action show {verified} services") == receipt
        history = alice("plan history")
        assert re.findall(r"Check #(\d+)", history) == ["3", "2", "1"], history
        assert history.count("2/2 verified") == 3, history

    def invocation(name: str) -> str:
        machine.succeed(user(name, "systemctl --user is-active --quiet demo.service"))
        value = machine.succeed(user(name, "systemctl --user show demo.service --property=InvocationID --value"))
        assert re.fullmatch(r"[a-f0-9]{32}", value.strip()), value
        return value.strip()

    with subtest("a separate exact approval restarts only Alice's service and only once"):
        for name in ("alice", "bob"):
            machine.succeed(user(name, "systemctl --user start demo.service"))
        old = invocation("alice")
        untouched = invocation("bob")
        scope = "systemd:restart-user-service"
        restart = "systemd.restart-user-service --version 1 --handoff 0"
        blocked = machine.succeed(user("bob", "pikanix " + create + scope)).strip()
        machine.fail(user("bob", f"pikanix policy approve {blocked} {restart} --unit demo.service"))
        machine.fail(user("bob", f"pikanix capability run {blocked} repair {restart}"))
        machine.fail(user("alice", "pikanix " + create + scope + " --read-only"))
        repair = alice(create + scope)
        approve = f"policy approve {repair} {restart}"
        run = f"capability run {repair} repair {restart}"
        machine.fail(user("alice", f"pikanix {approve}"))
        machine.fail(user("alice", f"pikanix {approve} --unit other.service"))
        machine.fail(user("alice", f"pikanix {run}"))
        assert invocation("alice") == old
        alice(f"{approve} --unit demo.service")
        result = alice(run)
        new = invocation("alice")
        assert new != old and "Verified" in result, result
        assert "demo.service" in result and old in result and new in result, result
        assert "Recorded" in alice(run)
        machine.fail(user("alice", f"pikanix capability run {repair} second {restart}"))
        assert invocation("alice") == new and invocation("bob") == untouched
        assert machine.succeed("readlink /run/current-system").strip() == current

    with subtest("a denied check leaves the original tasks visible and offers a permitted scope"):
        def bob_check(cmd: str, answer: str, expected: int) -> str:
            terminal = f"printf '%s\\n' {answer} | timeout 30 script -qec {shlex.quote(cmd)} /dev/null"
            code, transcript = machine.execute(user("bob", terminal))
            assert code == expected, transcript
            return transcript

        denied_check = bob_check("pikanix plan check", "no", 1)
        assert "Check #1 saved" in denied_check and denied_check.count("system policy denies") == 3, denied_check
        bob_state = user("bob", "sha256sum .local/state/pikanix/tasks.json")
        original = machine.succeed(bob_state)
        scope_hint = "pikanix plan check --reuse nixos.current-system@1"
        reuse_preview = machine.succeed(user("bob", "pikanix plan check --preview --reuse"))
        assert "Check #1   0/3 verified" in reuse_preview and reuse_preview.count("NixOS: no") == 3, reuse_preview
        allowed_preview = machine.succeed(user("bob", scope_hint + " --preview"))
        assert "1 new owner task." in allowed_preview and "NixOS: yes   Manual: allow" in allowed_preview, allowed_preview
        for _ in range(2):
            report = machine.succeed(user("bob", "pikanix status --ping"))
            assert "All pending steps currently denied" in report and "pikanix policy explain" in report, report
            assert "pikanix plan report --check 1" in report and "plan resume 1" not in report, report
            assert scope_hint in report and "3 pending" in report, report
        assert "No tasks created." in bob_check(scope_hint, "no", 0)
        assert machine.succeed(bob_state) == original
        accepted = bob_check(scope_hint, "yes", 0)
        assert "Check #2 saved" in accepted and current in accepted, accepted
        history = machine.succeed(user("bob", "pikanix plan history"))
        assert "Check #1   0/3 verified   3 pending" in history and "Check #2   1/1 verified" in history, history

    with subtest("single-check selection saves one task and resumes it without replaying the service query"):
        machine.fail("systemctl start pikanix-broken.service")
        try:
            machine.succeed("systemctl is-failed --quiet pikanix-broken.service")
            failed_invocation = machine.succeed(
                "systemctl show pikanix-broken.service --property=InvocationID --value"
            ).strip()
            assert re.fullmatch(r"[a-f0-9]{32}", failed_invocation), failed_invocation

            def pick_check(answers: str, expected: int) -> str:
                command = "pikanix plan check --pick"
                terminal = f"printf '%s\\n' {answers} | timeout 30 script -qec {shlex.quote(command)} /dev/null"
                code, transcript = machine.execute(user("alice", terminal))
                assert code == expected, transcript
                return transcript

            skipped = pick_check("2 yes no", 1)
            assert "Create a new check as owner?" in skipped and "approval skipped" in skipped, skipped
            before_text = alice("plan report --last --json")
            before = json.loads(before_text)
            assert before["progress"]["pending"] == 1, before
            assert before["steps"][0]["finding"]["kind"] == "unverified", before
            assert len(before["steps"]) == 1 and before["steps"][0]["capability"] == "systemd.failed-services", before
            check = before["check"]

            resumed = pick_check("2 yes yes", 0)
            assert f"Resume check #{check}" in resumed and f"Resuming check #{check}" in resumed, resumed
            after_text = alice("plan report --last --json")
            after = json.loads(after_text)
            assert after["check"] == check, after
            assert len(after["steps"]) == 1, after
            assert after["steps"][0]["task"] == before["steps"][0]["task"], after
            assert after["steps"][0]["finding"]["kind"] == "failed_services", after
            assert after["steps"][0]["finding"]["total"] == 1, after
            assert after["progress"]["verified"] == 1, after
            task = after["steps"][0]["task"]
            receipt = alice(f"action show {task} services")
            assert receipt.count("Attempt ") == 1, receipt
            assert alice("plan report --last --json") == after_text
            assert alice(f"action show {task} services") == receipt
            assert machine.succeed(
                "systemctl show pikanix-broken.service --property=InvocationID --value"
            ).strip() == failed_invocation
            machine.succeed("systemctl is-failed --quiet pikanix-broken.service")
        finally:
            machine.succeed("systemctl reset-failed pikanix-broken.service")

    with subtest("previous check comparison reuses the same scope while --last stays adjacent"):
        completed = json.loads(alice("plan report --last --json"))
        assert completed["progress"]["verified"] == 1 and len(completed["steps"]) == 1, completed
        previous_check = completed["check"]
        previous_task = completed["steps"][0]["task"]
        previous_receipt = alice(f"action show {previous_task} services")
        assert previous_receipt.count("Attempt ") == 1, previous_receipt

        def explicit_check(capability: str) -> str:
            command = f"pikanix plan check {capability}"
            terminal = f"printf '%s\\n' yes | timeout 30 script -qec {shlex.quote(command)} /dev/null"
            code, transcript = machine.execute(user("alice", terminal))
            assert code == 0, transcript
            return transcript

        other = explicit_check("nix.store-space@1")
        other_check = json.loads(alice("plan report --last --json"))["check"]
        assert f"Check #{other_check} saved" in other, other
        same = explicit_check("systemd.failed-services@1")
        same_report = json.loads(alice("plan report --last --json"))
        same_check = same_report["check"]
        assert same_check == other_check + 1, same_report
        assert f"Check #{same_check} saved" in same, same
        assert f"pikanix plan diff --previous {same_check}" in same, same

        saved_tasks = machine.succeed(f"sha256sum {tasks_file}")
        saved_receipt = alice(f"action show {previous_task} services")
        previous = alice("plan diff --previous")
        assert previous == alice(f"plan diff {previous_check} {same_check}"), previous
        assert f"Check #{previous_check} -> Check #{same_check}" in previous, previous
        assert alice(f"plan diff --previous {same_check}") == previous
        last = alice("plan diff --last")
        assert last == alice(f"plan diff {other_check} {same_check}"), last
        assert f"Check #{other_check} -> Check #{same_check}" in last, last
        assert machine.succeed(f"sha256sum {tasks_file}") == saved_tasks
        assert alice(f"action show {previous_task} services") == saved_receipt
        assert alice(f"action show {previous_task} services") == previous_receipt

    with subtest("the workbench resumes an existing check through the real executor"):
        alice("policy set systemd.failed-services --version 1 --decision ask")
        command = "pikanix plan check systemd.failed-services@1"
        terminal = f"printf '%s\\n' no | timeout 30 script -qec {shlex.quote(command)} /dev/null"
        code, transcript = machine.execute(user("alice", terminal))
        assert code == 1 and "approval skipped" in transcript, transcript
        before = json.loads(alice("plan report --last --json"))
        assert before["progress"]["pending"] == 1, before

        # The most recent group is the first item. Select it, review
        # resumption, confirm the group and separately approve the read.
        command = "printf '1\\nc\\nyes\\nyes\\n\\n' | timeout 30 script -qec 'pikanix tui' /dev/null"
        code, transcript = machine.execute(user("alice", command))
        assert code == 0 and f"Resuming check #{before['check']}" in transcript, transcript
        after = json.loads(alice("plan report --last --json"))
        assert after["check"] == before["check"], after
        assert after["steps"][0]["task"] == before["steps"][0]["task"], after
        assert after["progress"]["verified"] == 1, after
        receipt = alice(f"action show {after['steps'][0]['task']} services")
        assert receipt.count("Attempt ") == 1, receipt

    with subtest("workbench confirms the group and asks separately for every pending read"):
        def workbench(answers: str) -> str:
            cmd = f"printf '%s\\n' {answers} | timeout 30 script -qec 'pikanix tui' /dev/null"
            return machine.succeed(user("alice", cmd))

        preview = alice("tui --once --plain --review")
        assert preview.count("NixOS: yes   Manual: ask") == 3, preview
        partial = workbench('r yes yes no yes ""')
        assert partial.count("Approve this task on ") == 3 and "approval skipped" in partial, partial
        pending_group = json.loads(alice("plan report --last --json"))
        assert [s["progress"] for s in pending_group["steps"]] == ["verified", "pending", "verified"], pending_group
        resumed = workbench('r yes yes ""')
        assert resumed.count("Approve this task on ") == 1, resumed
        complete_group = json.loads(alice("plan report --last --json"))
        assert complete_group["check"] == pending_group["check"], complete_group
        assert complete_group["progress"]["verified"] == 3, complete_group
        for old, new in zip(pending_group["steps"], complete_group["steps"]):
            assert old["task"] == new["task"], new
            if old["progress"] == "verified":
                assert old == new, new

    with subtest("seven_manual_steps_collapse_to_three"):
        # Restore the default ask rule before measuring either route.
        machine.succeed(user("bob", f"pikanix policy remove {read}"))
        calls: list[str] = []

        def walk(command: str, answers: str = "") -> str:
            calls.append(command)
            if answers:
                return bob_check("pikanix " + command, answers, 0).replace("\r", "")
            return machine.succeed(user("bob", "umask 077 && pikanix " + command))

        # P5's explicit route, including a private plan and a task number.
        draft = walk("plan create --read-only nixos.current-system@1 > p5.json && cat p5.json")
        manual_id = json.loads(draft)["steps"][0]["task"]
        assert f"--confirm {manual_id}@0" in walk("plan show p5.json")
        assert "Scope: nixos:current-system" in walk(f"task show {manual_id}")
        assert "Authorization: approval required" in walk(f"policy explain {manual_id} {read}")
        walk(f"policy approve {manual_id} {inspect}")
        assert "Verified" in walk(f"plan run p5.json --confirm {manual_id}@0")
        original = walk(f"action show {manual_id} inspect")
        assert len(calls) == 7, calls
        assert f"Verification: Succeeded  Evidence: {current}" in original, original

        # The first call already shows the verified path. The other two
        # reopen it without carrying a file or task number across calls.
        calls.clear()
        checked = walk("plan check --reuse nixos.current-system@1", "yes yes")
        assert checked.count("Approve this task on ") == 1, checked
        assert f"Result: {current}\nEvidence: pikanix action show " in checked, checked
        assert "Running system path verified." in walk("status")
        reopened = walk("plan report --last")
        assert len(calls) <= 3, calls
        assert reopened.splitlines().count(f"Result: {current}") == 1, reopened
  '';
}
