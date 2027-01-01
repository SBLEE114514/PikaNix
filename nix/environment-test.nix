{ module, pkgs }:
{
  name = "pikanix-environment";
  nodes.machine = {
    imports = [ module ];
    environment.systemPackages = [ pkgs.util-linux ];
    services.pikanix = {
      enable = true;
      readers = [ 1001 ];
      tryJqUsers = [ 1000 ];
      tryRipgrepUsers = [ 1000 ];
      tryYqGoUsers = [ 1000 ];
      ttlSeconds = 120;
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

    machine.wait_for_unit("multi-user.target")
    for name, uid in [("alice", 1000), ("bob", 1001)]:
        machine.wait_for_unit(f"user@{uid}.service")
        machine.wait_for_unit("pikanix-executor.service", user=name)
        machine.wait_for_file(f"/run/user/{uid}/pikanix-executor.sock")
        machine.succeed(f"su - {name} -c 'mkdir -m 700 trial'")

    def user(command: str, name: str = "alice") -> str:
        uid = {"alice": 1000, "bob": 1001}[name]
        script = f"export XDG_RUNTIME_DIR=/run/user/{uid}; cd trial || exit 1; {command}"
        return f"su - {name} -c " + shlex.quote(script)

    def approve(
        args: str, name: str = "alice", *, reject: bool = False, answers: tuple[str, ...] = ("yes",)
    ) -> str:
        command = shlex.quote("pikanix env " + args)
        lines = " ".join(shlex.quote(line) for line in answers)
        terminal = f"printf '%s\\n' {lines} | timeout 90 script -qec {command} /dev/null"
        status, transcript = machine.execute(user(terminal, name))
        # Timing out at a second prompt must never count as a refusal.
        assert status in ((1, 2) if reject else (0,)), transcript
        return transcript

    def check_file(scope: str, tool: str, output: str) -> None:
        path = f"pikanix.{scope}.{tool}.json"
        record = {"schema": 1, "scope": scope, "tool": tool, "output": output}
        line = json.dumps(record, sort_keys=True, separators=(",", ":"))
        machine.succeed(user(f"printf '%s\\n' {shlex.quote(line)} | cmp - {path}"))
        machine.succeed(user(f"test -f {path} && test ! -L {path}"))

    def system_targets() -> str:
        return machine.succeed(
            "readlink -e /run/current-system && (readlink /nix/var/nix/profiles/system || true)"
        )

    def verify(task: int, path: str, expected: int) -> str:
        command = f'cli=$(command -v pikanix); PATH={path} "$cli" env verify {task}'
        status, report = machine.execute(user(command))
        assert status == expected, report
        assert "Original write receipt: recorded" in report, report
        assert "Configuration source and installation history: unverified" in report, report
        return report

    baseline = system_targets()
    jq = "${pkgs.lib.getBin pkgs.jq}"
    ripgrep = "${pkgs.lib.getBin pkgs.ripgrep}"
    yq = "${pkgs.lib.getBin pkgs.yq-go}"
    project = "pikanix.project.jq.json"
    keep = "keep 1 --scope project"
    apply = keep + " --apply"
    prompt = "Create this exact declaration?"
    state = "/home/alice/.local/state/pikanix/tasks.json"

    with subtest("only authorised users can try the pinned examples"):
        pid = machine.succeed("pgrep -u alice -x pikanix").strip()
        assert pid.isdigit(), pid
        machine.succeed(f'test "$(readlink /proc/{pid}/ns/net)" != "$(readlink /proc/1/ns/net)"')
        policy = json.loads(machine.succeed("cat /etc/pikanix/policy.json"))
        assert policy["tryJq"]["output"] == jq
        assert policy["tryRipgrep"]["output"] == ripgrep
        assert policy["tryYqGo"]["output"] == yq
        assert machine.succeed(user("pikanix agent list")).split() == ["pika", "Pika", "Agent", "default"]
        access = machine.succeed(user("pikanix status --ping"))
        assert "Executor replied" in access and "plan check" not in access, access
        assert "pikanix env try jq" in access and "pikanix env try ripgrep" in access, access
        assert "pikanix env try yq-go" in access, access
        machine.succeed(f"test ! -e {state}")
        approve("try jq", "bob", reject=True)
        approve("try ripgrep", "bob", reject=True)
        blocked = machine.succeed(user("pikanix status", "bob"))
        assert "pikanix task show 1" in blocked and "tryJqUsers" in blocked, blocked
        assert "pikanix env resume 1" not in blocked, blocked
        approve("try jq")
        recorded = machine.succeed(user("pikanix status --ping"))
        assert "pikanix env show 1" in recorded and "pikanix env try jq" not in recorded, recorded
        history = machine.succeed(user("pikanix env show 1"))
        assert "Sample result: pika" in history and "Recorded trial" in history, history
        approve("resume 1")
        trial = machine.succeed(user("pikanix task show 1"))
        assert "Verified" in trial, trial
        machine.succeed(user("test -z \"$(ls -A)\""))

    with subtest("choosing a scope cannot approve the file and a pipe cannot choose"):
        before = machine.succeed(f"sha256sum {state}")
        machine.fail(user("pikanix env keep 1"))
        machine.fail(user("printf 'project\\nyes\\n' | pikanix env keep 1 --apply"))
        rejected = approve("keep 1 --apply", reject=True)
        assert "choose exactly" in rejected and prompt not in rejected, rejected
        for choice, message in [("", "Cancelled."), ("temporary", "Trial only.")]:
            report = approve("keep 1 --apply", answers=(choice, "yes"))
            assert message in report and prompt not in report, report
        for scope in ("project", "user", "system"):
            report = approve("keep 1", answers=(scope, "yes"))
            assert f"Scope: {scope}" in report and "Preview only." in report and prompt not in report, report
        report = approve("keep 1 --apply", answers=("project", "no"))
        assert prompt in report and "No declaration created." in report, report
        machine.succeed(user(f"pikanix env {keep}"))
        machine.fail(user(f"printf 'yes\\n' | pikanix env {apply}"))
        machine.succeed(user("test -z \"$(ls -A)\""))
        assert machine.succeed(f"sha256sum {state}") == before

    with subtest("reconcile verifies the original file without replaying the trial or write"):
        approve(apply)
        check_file("project", "jq", jq)
        machine.fail(user(f"cat /home/alice/trial/{project}", "bob"))
        stamp = user(f"stat -c '%d:%i:%s:%y:%z' {project}")
        before = machine.succeed(stamp)
        machine.succeed(user("pikanix env reconcile 2"))
        saved = machine.succeed(f"sha256sum {state}")
        report = verify(2, f"{jq}/bin:$PATH", 0)
        assert "Scope: project" in report and f'First executable: "{jq}/bin/jq"' in report, report
        report = verify(2, "$PWD/empty", 1)
        assert "File matches:" in report and "First executable: unavailable" in report, report
        machine.succeed(user("mkdir other && ln -s /bin/sh other/jq"))
        report = verify(2, f"$PWD/other:{jq}/bin:$PATH", 1)
        assert "Another jq takes precedence" in report and "/other/jq" in report, report
        machine.succeed(user("mkdir loop && ln -s jq loop/jq"))
        report = verify(2, f"$PWD/loop:{jq}/bin:$PATH", 1)
        assert "First executable: unverified" in report and "/loop/jq" in report and "Matches jq" not in report, report
        assert machine.succeed(f"sha256sum {state}") == saved
        assert machine.succeed(stamp) == before
        check_file("project", "jq", jq)
        assert machine.succeed(user("pikanix task show 1")) == trial
        machine.fail(user("pikanix task show 3"))

    with subtest("entering the suggested offline shell can verify the original project declaration"):
        saved = machine.succeed(f"sha256sum {state}")
        show = machine.succeed(user("pikanix env show 1"))
        assert "Declaration task 2 (project)" in show and "pikanix env verify 2" in show, show
        commands = [line for line in show.splitlines() if line.startswith("nix ")]
        assert commands == [f"nix --extra-experimental-features 'nix-command flakes' shell --offline '{jq}'"], show
        machine.wait_for_unit("register-nix-paths.service")
        # Use the exact suggestion on a system without global feature flags.
        defaults = "NIX_CONFIG='experimental-features ='"
        machine.fail(user(f"{defaults} nix shell --offline '{jq}' --command true"))
        report = machine.succeed(user(f"{defaults} {commands[0]} --command pikanix env verify 2"))
        assert f'First executable: "{jq}/bin/jq"' in report and "File matches:" in report, report
        assert "Configuration source and installation history: unverified" in report, report
        here = machine.succeed(user(f"{defaults} {commands[0]} --command pikanix env verify --here"))
        assert "task 2" in here and "file matches" in here and "executable matches" in here, here
        assert machine.succeed(f"sha256sum {state}") == saved
        assert system_targets() == baseline

    with subtest("user and system declarations are distinct choices for ripgrep"):
        approve("try ripgrep")
        assert "Sample result: 2:ready: pika" in machine.succeed(user("pikanix env show 3"))
        for scope in ("user", "system"):
            machine.succeed(user(f"pikanix env keep 3 --scope {scope}"))
            machine.succeed(user(f"test ! -e pikanix.{scope}.ripgrep.json"))
        approve("keep 3 --scope user --apply")
        check_file("user", "ripgrep", ripgrep)
        machine.succeed(user("test ! -e pikanix.system.ripgrep.json"))
        assert "Scope: user" in verify(4, f"{ripgrep}/bin:$PATH", 0)
        approve("keep 3 --scope system --apply")
        check_file("system", "ripgrep", ripgrep)
        machine.succeed(user("pikanix env reconcile 5"))
        report = verify(5, f"{ripgrep}/bin:$PATH", 1)
        assert "Scope: system" in report and "Search: the running system's sw/bin" in report, report
        history = machine.succeed(user("pikanix env show 3"))
        for task, scope in [(4, "user"), (5, "system")]:
            assert f"Declaration task {task} ({scope})" in history and f"pikanix env verify {task}" in history, history
        assert history.count("Original write receipt: recorded") == 2, history
        assert system_targets() == baseline

    with subtest("history and a directory review keep project, user and system evidence separate"):
        saved = machine.succeed(f"sha256sum {state}")
        overview = machine.succeed(user("pikanix env history"))
        assert "pikanix env show 1" in overview and "pikanix env show 3" in overview, overview
        assert overview.count("receipt recorded") == 3 and "/home/alice" not in overview, overview
        assert "/nix/store/" not in overview and "jq" not in machine.succeed(user("pikanix env history ripgrep"))
        files = machine.succeed(user("pikanix env reconcile --here"))
        assert files.count("file matches") == 3 and "executable" not in files, files
        status, paths = machine.execute(user(f"PATH={jq}/bin:{ripgrep}/bin:$PATH pikanix env verify --here"))
        assert status == 1 and "pikanix env verify 5" in paths, paths
        for name in (project, "pikanix.user.ripgrep.json"):
            assert any(line.startswith(name) and "executable matches (PATH)" in line for line in paths.splitlines()), paths
        assert any(line.startswith("pikanix.system.ripgrep.json") and "executable matches" not in line
                   and "running system sw/bin" in line for line in paths.splitlines()), paths
        assert machine.succeed(f"sha256sum {state}") == saved
        assert system_targets() == baseline

    with subtest("a directory rename permits read-only review but a copy cannot substitute"):
        saved = machine.succeed(f"sha256sum {state}")
        machine.succeed(user("mv ../trial ../moved && mkdir -m 700 ../trial"))
        machine.succeed(user(f"cp ../moved/{project} ."))
        machine.fail(user("pikanix env reconcile 2"))
        machine.fail(user("pikanix env reconcile --here"))
        assert machine.succeed(user("cd ../moved && pikanix env reconcile --here")).count("file matches") == 3
        report = machine.succeed(user("cd ../moved && pikanix env reconcile 2"))
        assert "Directory moved: /home/alice/trial -> /home/alice/moved" in report, report
        machine.succeed(user("mv ../trial ../copy && mv ../moved ../trial"))
        assert machine.succeed(f"sha256sum {state}") == saved

    with subtest("duplicate submissions and manual edits cannot be overwritten"):
        approve(apply, reject=True)
        assert machine.succeed(stamp) == before
        machine.succeed(user(f"printf 'local edit\\n' > {project}"))
        report = verify(2, f"{jq}/bin:$PATH", 1)
        assert "Declaration file: changed" in report and "Matches jq" in report, report
        assert "local edit" not in report, report
        code, report = machine.execute(user("pikanix env reconcile --here"))
        assert code == 1 and "file changed" in report and report.count("file matches") == 2, report
        assert "local edit" not in report and "pikanix env reconcile 2" in report, report
        approve(apply, reject=True)
        machine.succeed(user(f"printf 'local edit\\n' | cmp - {project}"))
        check_file("user", "ripgrep", ripgrep)
        assert system_targets() == baseline
        machine.fail("test -e /etc/pikanix/activation.json")

    with subtest("only an explicit second confirmation saves the selected declaration"):
        report = approve("keep 1 --apply", answers=("user", "yes"))
        assert "Scope: user" in report and prompt in report and "Declaration task 6" in report, report
        check_file("user", "jq", jq)
        machine.succeed(user("pikanix env reconcile 6"))
        assert machine.succeed(user("pikanix task show 1")) == trial
        assert system_targets() == baseline

    with subtest("plan why traces a located program to an unverified test closure"):
        # Hand-written minimal closure for this check only. It is test data,
        # not an observation of the machine's real system graph.
        why_root = "/nix/store/00000000000000000000000000000000-nixos-system-why-test-data"
        why_closure = {
            why_root: {"narSize": 100, "references": [why_root, ripgrep]},
            ripgrep: {"narSize": 20, "references": []},
        }
        saved = machine.succeed(f"sha256sum {state}")
        machine.succeed(user("mkdir -p why-data"))
        machine.succeed(
            user(
                "printf '%s\\n' "
                + shlex.quote(json.dumps(why_closure))
                + " > why-data/closure.json"
            )
        )
        exact = machine.succeed(
            user(
                f'cli=$(command -v pikanix); PATH={ripgrep}/bin "$cli" plan why why-data/closure.json {ripgrep}'
            )
        )
        nodes = [line for line in exact.splitlines() if line.startswith("/nix/store/")]
        assert nodes == [why_root, ripgrep], exact
        observed = machine.succeed(
            user(
                f'cli=$(command -v pikanix); PATH={ripgrep}/bin "$cli" plan why why-data/closure.json --program rg'
            )
        )
        assert f'First executable: "{ripgrep}/bin/rg"' in observed, observed
        assert f'Resolved path: "{ripgrep}/bin/rg"' in observed, observed
        assert f'Store entry: "{ripgrep}"' in observed, observed
        assert "Unverified NixOS export" in observed, observed
        assert observed.index("Local observation") < observed.index("Unverified NixOS export"), observed
        assert [line for line in observed.splitlines() if line.startswith("/nix/store/")] == nodes, observed

        # A user script earlier on PATH shadows the Store binary. The command
        # must neither run it nor fall through to ripgrep.
        shadow_marker = "/home/alice/trial/why-data/shadow-ran"
        shadow_script = f"#!/bin/sh\nprintf ran > {shadow_marker}\n"
        machine.succeed(user("mkdir -p why-data/shadow"))
        machine.succeed(
            user(
                f"printf '%s' {shlex.quote(shadow_script)} > why-data/shadow/rg && chmod 755 why-data/shadow/rg"
            )
        )
        # The driver captures stdout. Return stderr there and check stdout separately.
        status, report = machine.execute(
            user(
                f'cli=$(command -v pikanix); PATH="$PWD/why-data/shadow:{ripgrep}/bin" "$cli" plan why why-data/closure.json --program rg 2>&1 >why-data/shadow.out'
            )
        )
        assert status == 1, report
        machine.succeed(user("test -f why-data/shadow.out && test ! -s why-data/shadow.out"))
        assert "why-data/shadow/rg" in report and "outside /nix/store" in report, report
        assert "Reference edges" not in report and "Unverified NixOS export" not in report, report
        assert ripgrep not in report, report
        machine.fail(f"test -e {shadow_marker}")

        # A miss is reported without a chain.
        machine.succeed(user("mkdir -p why-data/empty"))
        status, report = machine.execute(
            user(
                'cli=$(command -v pikanix); PATH="$PWD/why-data/empty" "$cli" plan why why-data/closure.json --program rg 2>&1 >why-data/empty.out'
            )
        )
        assert status == 1, report
        machine.succeed(user("test -f why-data/empty.out && test ! -s why-data/empty.out"))
        assert "no executable" in report, report
        assert "Reference edges" not in report and "Unverified NixOS export" not in report, report
        machine.fail(f"test -e {shadow_marker}")
        assert machine.succeed(f"sha256sum {state}") == saved
        assert system_targets() == baseline

    with subtest("yq-go is an independent trial with its own declaration and receipt"):
        # Bob may read the current system but has no yq-go trial permission.
        command = shlex.quote("pikanix env try yq-go")
        terminal = f"printf '%s\\n' yes | timeout 90 script -qec {command} /dev/null"
        status, bob_trial = machine.execute(user(terminal, "bob"))
        assert status == 1 and "Trial task" in bob_trial, bob_trial
        assert "Verified" not in bob_trial, bob_trial
        bob_match = re.search(r"Trial task (\d+)", bob_trial)
        assert bob_match is not None, bob_trial
        bob_id = bob_match.group(1)
        blocked = machine.succeed(user("pikanix status", "bob"))
        assert f"pikanix task show {bob_id}" in blocked and "tryYqGoUsers" in blocked, blocked
        assert f"pikanix env resume {bob_id}" not in blocked, blocked
        assert "pikanix env try yq-go" not in blocked, blocked

        # Alice skips approval first. The same task is resumed later, not recreated.
        terminal = f"printf '%s\\n' no | timeout 90 script -qec {command} /dev/null"
        status, skipped = machine.execute(user(terminal))
        assert status == 1 and "Trial task" in skipped, skipped
        assert "Approve this task" in skipped and "approval skipped" in skipped, skipped
        trial_match = re.search(r"Trial task (\d+)", skipped)
        assert trial_match is not None, skipped
        trial_id = trial_match.group(1)
        before_ids = [
            line.split("\t")[0]
            for line in machine.succeed(user("pikanix task list")).splitlines()
            if line.strip()
        ]
        created = machine.succeed(user(f"pikanix task show {trial_id}"))
        assert "Status: Created" in created and "Verified" not in created, created
        machine.fail(user(f"pikanix env show {trial_id}"))
        approve(f"resume {trial_id}")
        after_ids = [
            line.split("\t")[0]
            for line in machine.succeed(user("pikanix task list")).splitlines()
            if line.strip()
        ]
        assert before_ids == after_ids, (before_ids, after_ids)
        verified = machine.succeed(user(f"pikanix task show {trial_id}"))
        assert "Verified" in verified, verified
        history = machine.succeed(user(f"pikanix env show {trial_id}"))
        assert "Sample result: 8080" in history and "Recorded trial" in history, history

        # Saving and reading the receipt are separate choices from the trial.
        saved_transcript = approve(f"keep {trial_id} --scope project --apply")
        assert prompt in saved_transcript and "pikanix.project.yq-go.json" in saved_transcript, saved_transcript
        decl_match = re.search(r"Declaration task (\d+)", saved_transcript)
        assert decl_match is not None, saved_transcript
        decl_id = decl_match.group(1)
        check_file("project", "yq-go", yq)
        history = machine.succeed(user(f"pikanix env show {trial_id}"))
        assert f"Declaration task {decl_id} (project)" in history, history
        assert "Original write receipt: recorded" in history, history
        reconcile = machine.succeed(user(f"pikanix env reconcile {decl_id}"))
        assert "Original write receipt: recorded" in reconcile, reconcile
        assert "File matches: pikanix.project.yq-go.json" in reconcile, reconcile

        # The correct output and a shadowing yq are reported separately.
        saved_state = machine.succeed(f"sha256sum {state}")
        report = verify(int(decl_id), f"{yq}/bin:$PATH", 0)
        assert f'First executable: "{yq}/bin/yq"' in report, report
        assert "Matches yq in this process's PATH" in report, report
        machine.succeed(user("mkdir -p why-yq && ln -s /bin/sh why-yq/yq"))
        report = verify(int(decl_id), f"$PWD/why-yq:{yq}/bin:$PATH", 1)
        assert "Another yq takes precedence" in report and "/why-yq/yq" in report, report
        assert machine.succeed(f"sha256sum {state}") == saved_state
        assert system_targets() == baseline
  '';
}
