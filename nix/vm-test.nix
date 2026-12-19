{ module }:
{
  name = "pikanix-executor";
  nodes.machine = {
    imports = [ module ];
    virtualisation.writableStore = true;
    virtualisation.writableStoreUseTmpfs = false;
    services.pikanix = {
      enable = true;
      readers = [
        1000
        1001
      ];
      builders = [ 1000 ];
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

    def user(name: str, cmd: str) -> str:
        uid = {"alice": 1000, "bob": 1001}[name]
        return f"su - {name} -c " + shlex.quote(f"export XDG_RUNTIME_DIR=/run/user/{uid}; " + cmd)

    def alice(cmd: str) -> str:
        return machine.succeed(user("alice", "pikanix " + cmd)).strip()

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

    with subtest("ordinary user, read-only system inspection and durable evidence"):
        current = machine.succeed("readlink /run/current-system").strip()
        task = alice(create + "nixos:current-system")
        assert "Verified" in alice(f"capability run {task} read {inspect}")
        assert current in alice(f"artifact show {task} result.read")
        machine.fail(user("bob", f"pikanix task show {task}"))
        machine.fail(user("bob", "test -r /home/alice/.local/state/pikanix/tasks.json"))
        machine.fail(user("alice", f"pikanix capability run {task} wrong {probe}"))
        alice(f"task complete {task} --through read --evidence inspected")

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
        bob = machine.succeed(user("bob", "pikanix " + create + "nix:probe")).strip()
        machine.fail(user("bob", f"pikanix capability run {bob} build {probe}"))
        assert "Status: Created" in machine.succeed(user("bob", f"pikanix task show {bob}"))
        machine.fail(f"nix-store --check-validity {output}")
        build = alice(create + "nix:probe")
        assert "Verified" in alice(f"capability run {build} build {probe}")
        assert output in alice(f"artifact show {build} result.build")
        assert machine.succeed(f"nix-store --query --deriver {output}").strip() == drv
        assert machine.succeed("readlink /run/current-system").strip() == current

    with subtest("daemon outage cannot be repaired by replay or an owner receipt"):
        lost = alice(create + "nix:probe")
        machine.succeed("systemctl stop nix-daemon.socket nix-daemon.service")
        machine.fail(user("alice", f"pikanix capability run {lost} uncertain {probe}"))
        assert "Status: NeedsReview" in alice(f"task show {lost}")
        machine.succeed("systemctl start nix-daemon.socket")
        machine.fail(user("alice", f"pikanix capability run {lost} uncertain {probe}"))
        machine.fail(user("alice", f"pikanix action receipt {lost} uncertain --attempt 1 "
                                   "--outcome succeeded --evidence manual"))
        alice(f"task handoff {lost} --after 0")
        result = alice(f"capability reconcile {lost} uncertain nix.build-probe --version 1 --handoff 1")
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
        assert "Recorded" in alice(f"capability run {build} build {probe}")
        alice(f"task revoke {build} --after 0")
        machine.fail(user("alice", f"pikanix capability run {build} late nix.build-probe --version 1 --handoff 1"))
        alice(f"task resume {build} --after 1")
        machine.fail(user("alice", f"pikanix capability run {build} stale {probe}"))
        alice(f"task cancel {build}")
        assert "Status: Cancelled" in alice(f"task show {build}")
  '';
}
