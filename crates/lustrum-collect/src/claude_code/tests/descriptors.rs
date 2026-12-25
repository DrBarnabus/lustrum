use serde_json::{Value, json};

use super::{fixtures::*, *};

fn descriptor(tool: &str, input: &Value) -> Option<String> {
    let call = tool_use("toolu_1", tool, &input.to_string());
    let mut message = only_message(Main, &[Main.reply(1, "msg_1", &call)]);
    message.tool_calls.remove(0).descriptor
}

fn host(url: &str) -> Option<String> {
    descriptor("WebFetch", &json!({ "url": url, "prompt": CONTENT }))
}

#[test]
fn a_descriptor_comes_from_one_field_of_the_input() {
    let descriptors: Vec<_> = described_calls()
        .iter()
        .map(|(name, input)| (*name, descriptor(name, &serde_json::from_str(input).unwrap())))
        .collect();

    let expected = [
        ("Bash", "git commit"),
        ("PowerShell", "PowerShell"),
        ("Read", "/srv/orchard/pears.rs"),
        ("Edit", "/srv/orchard/pears.rs"),
        ("Write", "/srv/orchard/pears.rs"),
        ("Agent", "general-purpose"),
        ("Skill", "orchard:prune-trees"),
        ("WebFetch", "example.com"),
    ];
    assert_eq!(descriptors, expected.map(|(name, text)| (name, Some(text.to_owned()))));
    let notebook = json!({ "notebook_path": "/srv/orchard/pears.ipynb", "new_source": CONTENT });
    assert_eq!(
        descriptor("NotebookEdit", &notebook).as_deref(),
        Some("/srv/orchard/pears.ipynb")
    );
    assert_eq!(
        descriptor("Task", &json!({ "subagent_type": "Explore" })).as_deref(),
        Some("Explore")
    );
}

#[test]
fn any_other_tool_has_no_descriptor() {
    let input = json!({
        "command": "git status", "file_path": "/srv", "path": "/srv", "url": "https://example.com", "skill": "prune",
        "subagent_type": "Explore", "name": "prune", "pattern": "pears", "query": "pears",
    });
    for tool in [
        "Grep",
        "Glob",
        "WebSearch",
        "Workflow",
        "Monitor",
        "AskUserQuestion",
        "mcp__fruit__pick",
    ] {
        assert_eq!(descriptor(tool, &input), None, "{tool}");
    }
}

#[test]
fn an_input_without_the_right_field_gives_no_descriptor() {
    for (tool, field) in [
        ("Bash", "command"),
        ("PowerShell", "command"),
        ("Read", "file_path"),
        ("NotebookEdit", "notebook_path"),
        ("Skill", "skill"),
        ("Agent", "subagent_type"),
        ("WebFetch", "url"),
    ] {
        for value in [json!(null), json!(""), json!(5), json!(["ls"]), json!({ "ls": "ls" })] {
            assert_eq!(descriptor(tool, &json!({ field: value })), None, "{tool} {value}");
        }
        assert_eq!(descriptor(tool, &json!({ "text": "ls" })), None);
        assert_eq!(descriptor(tool, &json!(["ls"])), None);
        assert_eq!(descriptor(tool, &json!("ls")), None);
    }
}

#[test]
fn text_that_does_not_look_like_a_path_or_a_name_is_left_out() {
    for path in ["/srv/pears\nplums", "/srv/\0", &"/pears".repeat(1000)] {
        assert_eq!(descriptor("Read", &json!({ "file_path": path })), None, "{path:?}");
    }
    let windows = r"C:\my orchard\Äpfel.rs";
    assert_eq!(
        descriptor("Read", &json!({ "file_path": windows })).as_deref(),
        Some(windows)
    );

    for name in ["prune the trees", "prune\n", "prune=trees", &"prune".repeat(100)] {
        assert_eq!(descriptor("Skill", &json!({ "skill": name })), None, "{name:?}");
        assert_eq!(descriptor("Agent", &json!({ "subagent_type": name })), None, "{name:?}");
    }
}

#[test]
fn a_name_that_looks_like_a_secret_is_left_out() {
    let secrets = [
        "AKIAZEBRAZEBRA7ZEBRA",
        "ghp_a1B2c3D4e5F6g7H8i9J0",
        "9f86d081884c7d65",
        "orchard:sk-ant-api03-a1B2c3D4e5F6",
        "web/4111111111111111:prune",
    ];
    for name in secrets {
        assert_eq!(descriptor("Skill", &json!({ "skill": name })), None, "{name}");
        assert_eq!(descriptor("Agent", &json!({ "subagent_type": name })), None, "{name}");
    }
    for name in [
        "orchard-tools:pick-the-ripest-pears-and-plums",
        "web/orchard:prune",
        "PearPicker2",
    ] {
        assert_eq!(descriptor("Skill", &json!({ "skill": name })).as_deref(), Some(name));
    }
}

#[test]
fn only_the_host_of_a_url_is_kept() {
    for url in [
        "https://example.com",
        "http://example.com:8080/pears?q=pears#pears",
        "https://EXAMPLE.com/@ann/pears",
        " https://example.com/pears\n",
    ] {
        assert_eq!(host(url).as_deref(), Some("example.com"), "{url:?}");
    }
    assert_eq!(host("https://192.0.2.1/pears").as_deref(), Some("192.0.2.1"));
}

#[test]
fn a_url_whose_host_is_not_certain_gives_no_descriptor() {
    for url in [
        "example.com/pears",
        "pears",
        "https://",
        "https:///",
        "https://ann:pears@example.com/",
        "https://ann@example.com/",
        "https://:pears@example.com/",
        "https://example.com@example.com/",
        "https://ann%40pears:p%2Fq@example.com",
        "https://ann:p@ss.word/x@example.com",
        "https://pears#plums@example.com",
        "https://pears/plums@example.com",
        "https://ann:pears#plums@example.com",
        "https://123456#x@example.com",
        "https://0x7f.1/pears",
        "https://exa mple.com",
        "https://exa\tmple.com",
        "https://ex%61mple.com",
        "https://bücher.example/pears",
        "https:\\\\example.com\\pears",
        "https:example.com",
        "https://localhost/pears",
        "data:text/plain,example.com",
        "file://example.com/pears",
        "ssh://git@example.com/pears",
        "javascript:pears.com",
    ] {
        assert_eq!(host(url), None, "{url:?}");
    }
    assert_eq!(host(&format!("https://{}com", "pears.".repeat(100))), None);
}
