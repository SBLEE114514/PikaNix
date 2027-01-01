mod common;
use common::State;
use serde_json::{Value, json};
use std::fs;

const CAP: &str = "nixos.program-origin";
const PIN: &str = "nixos.program-origin@1";
const SCOPE: &str = "nixos:program-origin";
const PACKAGE: &str = "/nix/store/11111111111111111111111111111111-tool-1";
const ASK: &[&str] = &["policy", "set", CAP, "--version", "1", "--decision", "ask"];

fn read(s: &State) -> Value {
    serde_json::from_slice(&fs::read(s.file()).unwrap()).unwrap()
}

fn reject(s: &State, data: &Value) {
    let bytes = serde_json::to_vec(data).unwrap();
    fs::write(s.file(), &bytes).unwrap();
    s.fails(&["task", "list"]);
    s.fails(common::CREATE);
    assert_eq!(fs::read(s.file()).unwrap(), bytes);
}

#[test]
fn preview_only_then_manual_approval_and_source_backup() {
    let s = State::new();
    let preview = s.ok(&["tui", "--once", "--plain", "--preview", PIN]);
    assert!(
        preview.contains("Preview only") && preview.contains(SCOPE),
        "{preview}"
    );
    assert!(!preview.contains("plan check"));
    assert!(!s.file().parent().unwrap().exists());
    s.fails(&["plan", "create", PIN]);
    s.fails(&["plan", "check", "--preview", PIN]);
    s.fails(&[
        "policy",
        "set",
        CAP,
        "--version",
        "1",
        "--decision",
        "allow",
    ]);
    let mut task = common::CREATE.to_vec();
    task[5] = SCOPE;
    task.push("--read-only");
    s.ok(&task);
    let before = fs::read(s.file()).unwrap();
    assert_eq!(read(&s)["version"], 2);
    assert_eq!(
        s.ok(&["status", "--next"]),
        format!("pikanix policy explain 1 {CAP} --version 1\n")
    );
    s.fails(&[
        "policy",
        "approve",
        "1",
        CAP,
        "--version",
        "1",
        "--handoff",
        "0",
    ]);
    s.fails(&["plan", "export", "1"]);
    assert_eq!(fs::read(s.file()).unwrap(), before);
    s.ok(ASK);
    assert_eq!(
        fs::read(s.file().with_file_name("tasks.v2.json.bak")).unwrap(),
        before
    );
    let mut data = read(&s);
    assert_eq!(data["version"], 13);
    data["version"] = 12.into();
    reject(&s, &data);
    data["version"] = 13.into();
    data["policy"]["rules"][0]["decision"] = "allow".into();
    reject(&s, &data);
}

fn observed(s: &State) -> Value {
    s.ok(ASK);
    let mut data = read(s);
    let mut fixture: Value =
        serde_json::from_str(include_str!("fixtures/tasks-v5-diagnostic.json")).unwrap();
    let task = &mut fixture["tasks"][0];
    task["owner"] = data["policy"]["owner"].clone();
    task["scope"] = SCOPE.into();
    let progress = &mut task["progress"];
    let action = &mut progress["actions"][0];
    let baseline = format!(
        "{} | programs=a,b,c,d",
        action["baseline"].as_str().unwrap()
    );
    let reference = format!("pikanix:report:v1:1/inspect | {baseline}");
    action["baseline"] = baseline.clone().into();
    action["capability"] = CAP.into();
    action["execution"]["resource"] = SCOPE.into();
    action["execution"]["facts"] = json!({"v2":{"program-origin":{"programs":[
        {"name":"a","output":PACKAGE,"listed":true},
        {"name":"b","output":PACKAGE.replace("1111","2222"),"listed":false},
        {"name":"c","output":null,"listed":null},
        {"name":"d","output":null,"listed":null}
    ]}}});
    action["attempts"][0]["verification"]["evidence"] = reference.clone().into();
    progress["artifacts"][0]["reference"] = reference.into();
    let approval = &mut task["authority"]["approval"];
    approval["capability"] = CAP.into();
    approval["resource"] = SCOPE.into();
    approval["baseline"] = baseline.into();
    data["tasks"] = fixture["tasks"].take();
    data["policy"]["rules"] = json!([]);
    data
}

#[test]
fn offline_origin_is_bound_to_the_original_action_even_after_handoff() {
    let s = State::new();
    let mut data = observed(&s);
    let old_approval = data["tasks"][0]["authority"]["approval"].clone();
    let path = "/tasks/0/progress/actions/0/execution/facts/v2/program-origin/programs";
    let show = || s.ok(&["action", "show", "1", "inspect"]);
    fs::write(s.file(), serde_json::to_vec(&data).unwrap()).unwrap();
    let report = show();
    assert!(
        report.contains(&format!("a: output={PACKAGE} listed=yes")),
        "{report}"
    );
    assert!(report.contains("listed=no") && report.contains("c: output=unknown listed=unknown"));
    for (field, value) in [("output", json!(PACKAGE)), ("listed", Value::Null)] {
        let mut bad = data.clone();
        bad.pointer_mut(path).unwrap()[1][field] = value;
        reject(&s, &bad);
    }
    let mut forged = data.clone();
    forged["tasks"][0]["authority"]["approval"] = Value::Null;
    forged["tasks"][0]["context"]["agent"] = "pika".into();
    reject(&s, &forged);
    fs::write(s.file(), serde_json::to_vec(&data).unwrap()).unwrap();
    s.ok(&["task", "handoff", "1", "--after", "0", "--to", "pika"]);
    assert_eq!(read(&s)["tasks"][0]["authority"]["approval"], Value::Null);
    assert_eq!(show(), report);
    data = read(&s);
    let observations = data.pointer_mut(path).unwrap();
    for item in observations.as_array_mut().unwrap() {
        item["listed"] = Value::Null;
    }
    fs::write(s.file(), serde_json::to_vec(&data).unwrap()).unwrap();
    assert!(show().contains(&format!("a: output={PACKAGE} listed=unknown")));
    s.ok(common::CREATE);
    assert_eq!(read(&s).pointer(path), data.pointer(path));
    for (field, value) in [
        ("/version", json!(12)),
        (
            "/checks",
            json!([{"id":1,"steps":[{"task":1,"capability":CAP,"version":"1"}]}]),
        ),
        ("/tasks/0/authority/approval", old_approval),
    ] {
        let mut bad = data.clone();
        *bad.pointer_mut(field).unwrap() = value;
        reject(&s, &bad);
    }
    for (field, value) in [
        ("name", json!("b")),
        ("name", json!("../../etc")),
        ("output", json!("/tmp/a")),
        ("output", json!(format!("{PACKAGE}.drv"))),
        ("listed", json!("yes")),
        ("extra", json!(0)),
    ] {
        let mut bad = data.clone();
        bad.pointer_mut(path).unwrap()[0][field] = value;
        reject(&s, &bad);
    }
    let programs = data.pointer(path).unwrap();
    for items in [
        json!([programs[0]]),
        json!([
            programs[0],
            programs[1],
            programs[2],
            programs[3],
            programs[0]
        ]),
        {
            let mut items = programs.clone();
            items[2]["listed"] = false.into();
            items
        },
    ] {
        let mut bad = data.clone();
        *bad.pointer_mut(path).unwrap() = items;
        reject(&s, &bad);
    }
}
