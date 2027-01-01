"""Check the project's Markdown, regression index and public CLI examples."""

import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.parse import unquote, urlsplit


ROOT = Path(__file__).resolve().parents[1]
QUICK = [
    "status",
    "plan check --preview",
    "capability list",
    "capability show nixos.system-generations",
]
PINS = ["nixos.system-generations@1", "systemd.failed-services@1", "nix.store-space@1"]


def markdown(path):
    # Examples are not live links or registry rows. Preserve source line numbers.
    return re.sub(
        r"(?ms)^ {0,3}(`{3,}|~{3,})[^\n]*\n.*?^ {0,3}\1[ \t]*$",
        lambda m: "\n" * m[0].count("\n"),
        path.read_text(encoding="utf-8"),
    )


def check_links():
    pages = {}
    anchors = {}
    for path in [*ROOT.glob("*.md"), *(ROOT / "docs").rglob("*.md")]:
        body = markdown(path)
        pages[path] = re.sub(r"(`+)[^`\n]*\1", "", body)
        anchors[path] = set(re.findall(r"""<a (?:name|id)=["']([^"']+)["']""", pages[path]))
        for heading in re.findall(r"(?m)^#{1,6} (.+)$", body):
            anchors[path].add(re.sub(r"[^\w -]", "", heading.lower().strip()).replace(" ", "-"))

    count = 0
    for page, body in pages.items():
        for line, text in enumerate(body.splitlines(), 1):
            links = re.findall(r"(?:\]\(|^ {0,3}\[[^]]+\]:)\s*<?([^\s)>]+)", text)
            links += re.findall(r"""(?:href|src)=["']([^"']+)["']""", text)
            for link in links:
                url = urlsplit(link)
                if url.scheme or url.netloc:
                    continue
                target = (page.parent / unquote(url.path)).resolve() if url.path else page
                if (
                    not target.is_relative_to(ROOT)
                    or not target.exists()
                    or (url.fragment and unquote(url.fragment) not in anchors.get(target, ()))
                ):
                    sys.exit(f"{page.relative_to(ROOT)}:{line} broken local link {link}")
                count += 1
    print(f"Checked {count} local references in {len(pages)} Markdown files")


def check_regressions():
    index = Path("docs/design/regressions.md")
    text = (ROOT / index).read_text(encoding="utf-8")
    cases = re.findall(r"(?m)^- (\w+) · \[`(\w+)`\]\(\.\./\.\./tests/(\w+)\.rs\)", text)
    if not cases or len(cases) != len(re.findall(r"\]\(\.\./\.\./tests/\w+\.rs\)", text)):
        sys.exit(f"{index} must link each case to its test function")
    for suite, name, stem in cases:
        source = (ROOT / "tests" / f"{stem}.rs").read_text(encoding="utf-8")
        if suite != stem or not re.search(rf"(?m)^#\[test\]\s+fn {name}\(", source):
            sys.exit(f"{index} refers to a missing test {suite}::{name} in tests/{stem}.rs")
    print(f"Checked {len(cases)} regression test references")


def check_capabilities(registry):
    page = "docs/reference/capabilities.md"
    # Count every row in the capability tables, even if a pin is malformed.
    # The separate administrator table does not register user capabilities.
    entries = []
    for block in re.split(r"\n[ \t]*\n", markdown(ROOT / page)):
        lines = block.strip().splitlines()
        if not lines or not re.match(r"\|?\s*能力与版本\s*\|\s*任务范围\s*\|", lines[0]):
            continue
        columns = lines[0].strip().strip("|").split("|")
        separators = lines[1].strip().strip("|").split("|") if len(lines) > 1 else []
        if len(columns) != len(separators) or not all(
            re.fullmatch(r":?-+:?", cell.strip()) for cell in separators
        ):
            sys.exit(f"{page} invalid capability table header: {lines[0]}")
        entries.extend(lines[2:])
    if len(entries) != len(registry):
        sys.exit(f"{page} has {len(entries)} capability rows, CLI lists {len(registry)}")
    rows = []
    for entry in entries:
        match = re.match(r"\s*\|?\s*`([^`]+@[^`]+)`\s*\|\s*`([^`]+)`\s*\|", entry)
        if not match:
            sys.exit(f"{page} invalid capability row: {entry}")
        rows.append(match.groups())
    if sorted(rows) != sorted(registry):
        sys.exit(f"{page} capability table differs from the CLI: {set(rows) ^ set(registry)}")


def check_readme(page):
    text = (ROOT / page).read_text(encoding="utf-8")
    # Compare complete examples, including the temporary state directory. Never run Markdown.
    blocks = [
        [" ".join(line.split()) for line in block.replace("\\\n", "").splitlines() if line.strip()]
        for block in re.findall(r"(?ms)^```sh[ \t]*\n(.*?)^```[ \t]*$", text)
    ]
    cli = "./target/debug/pikanix"
    quick = ["cargo build --locked", *(f"{cli} {cmd}" for cmd in QUICK)]
    plan = [
        "(",
        "set -eu",
        "umask 077",
        "XDG_STATE_HOME=$(mktemp -d)",
        "export XDG_STATE_HOME",
        f"p={cli}",
        'draft="$XDG_STATE_HOME/plan.json"',
        f'"$p" plan create --read-only {" ".join(PINS)} > "$draft"',
        '"$p" plan show "$draft"',
        '"$p" task list',
        "printf '%s\\n' \"$draft\"",
        ")",
    ]
    if quick not in blocks:
        sys.exit(f"{page} quick start differs from the tested CLI commands")
    if plan not in blocks:
        sys.exit(f"{page} read-only plan differs from the tested temporary example")

    # Positional examples (e.g. workflow names) can be translated.
    commands = re.findall(
        r'(?m)(?:`pikanix |^pikanix |"\$p" )([a-z-]+(?: [a-z][a-z-]*)?)([^`\n]*)',
        text.replace("\\\n", ""),
    )
    return {(cmd, tuple(re.findall(r"--[a-z0-9-]+", args))) for cmd, args in commands}


def check_examples(cli, tmp):
    state = tmp / "state"
    env = {"HOME": str(tmp), "XDG_STATE_HOME": str(state), "XDG_RUNTIME_DIR": str(tmp)}

    def run(*args):
        result = subprocess.run(
            [cli, *args], cwd=tmp, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True
        )
        if result.returncode:
            sys.exit(f"Failed to run pikanix {' '.join(map(str, args))}")
        return result.stdout

    status, preview, catalog, detail = [run(*cmd.split()) for cmd in QUICK]
    if state.exists() or "No saved checks" not in status or "Preview only" not in preview:
        sys.exit("Quick start must work on an empty account without writing state")
    if re.findall(r"(?m)^([\w.-]+@\d+)\s", preview) != PINS:
        sys.exit("Previewed checks differ from the documented read-only plan")
    if "Scope: nixos:system-generations" not in detail:
        sys.exit("Unexpected system generation scope")
    registry = []
    for line in catalog.splitlines():
        name, version, scope, _ = line.split("\t", 3)
        registry.append((f"{name}@{version}", scope))

    check_capabilities(registry)
    en = check_readme("README.md")
    zh = check_readme("README.zh-CN.md")
    if en != zh:
        sys.exit(f"README.md and README.zh-CN.md differ in operations or flags: {en ^ zh}")
    for command, flags in sorted(en):
        help_text = run("help", *command.split())
        for flag in flags:
            if flag not in help_text.split():
                sys.exit(f"Unknown README option for pikanix {command}: {flag}")

    draft = state / "plan.json"
    data = run("plan", "create", "--read-only", *PINS)
    draft.write_text(data, encoding="utf-8")
    steps = json.loads(data)["steps"]
    if [f"{step['capability']}@{step['version']}" for step in steps] != PINS:
        sys.exit("Saved plan differs from the documented checks")
    shown = run("plan", "show", draft)
    tasks = run("task", "list").splitlines()
    if (
        len(tasks) != len(PINS)
        or any("\tCreated\t" not in t for t in tasks)
        or shown.count("Enforced scope: read-only") != len(PINS)
    ):
        sys.exit("The saved plan must leave three read-only tasks in Created")
    print(
        f"Checked quick start, plan, {len(en)} command forms "
        f"in both READMEs, and {len(registry)} entries in the capability registry"
    )


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit("Usage: python3 tools/check_docs.py ./target/debug/pikanix")
    check_links()
    check_regressions()
    with tempfile.TemporaryDirectory() as directory:
        check_examples(Path(sys.argv[1]).resolve(), Path(directory))
