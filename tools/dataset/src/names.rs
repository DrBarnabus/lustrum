use crate::{proportions, sample::Rng};

const WORDS: &[&str] = &[
    "amber", "anchor", "aspen", "badger", "basalt", "beacon", "birch", "bramble", "brook", "cairn", "cedar", "cinder",
    "cobalt", "copper", "coral", "crane", "delta", "dune", "ember", "falcon", "fennel", "fjord", "flint", "gable",
    "garnet", "glade", "harbour", "hazel", "heron", "indigo", "ivory", "jasper", "juniper", "kestrel", "lantern",
    "larch", "linden", "lumen", "maple", "marlin", "meadow", "mica", "nettle", "onyx", "osprey", "otter", "pebble",
    "quartz", "quill", "raven", "reed", "rowan", "saffron", "sorrel", "spruce", "tansy", "thistle", "timber", "umber",
    "vale", "walnut", "willow", "wren", "yarrow",
];
const VERBS: &[&str] = &[
    "Add", "Fix", "Tidy", "Speed up", "Rework", "Document", "Test", "Review", "Plan", "Remove", "Rename", "Check",
];
const FOLDERS: &[&str] = &[
    "src", "tests", "docs", "scripts", "config", "lib", "api", "core", "store", "ui",
];
const EXTENSIONS: &[&str] = &["rs", "ts", "md", "toml", "json", "py", "sql", "yml"];
const BRANCH_KINDS: &[&str] = &["feat", "fix", "chore", "docs"];
const PROGRAMS: &[&str] = &[
    "git status",
    "cargo test",
    "grep",
    "ls",
    "cat",
    "cargo build",
    "git diff",
    "sed",
    "rg",
    "find",
    "git log",
    "cargo clippy",
    "npm run",
    "python",
    "just check",
    "gh pr",
    "head",
    "git commit",
    "wc",
    "mkdir",
    "git add",
    "npm test",
    "cargo fmt",
    "curl",
    "jq",
    "tail",
    "sort",
    "echo",
    "docker compose",
    "make",
];
const MCP_TOOLS: &[(&str, &str)] = &[
    ("tracker", "list_issues"),
    ("tracker", "get_issue"),
    ("tracker", "add_comment"),
    ("browser", "navigate"),
    ("browser", "snapshot"),
    ("browser", "click"),
    ("docs", "search"),
    ("docs", "read_page"),
    ("library", "resolve"),
    ("library", "query"),
    ("warehouse", "run_query"),
    ("warehouse", "list_tables"),
    ("chat", "read_thread"),
    ("chat", "post_message"),
    ("calendar", "list_events"),
    ("design", "get_frame"),
    ("metrics", "get_series"),
    ("metrics", "list_alerts"),
];

pub fn word(rng: &mut Rng) -> &'static str {
    rng.pick(WORDS)
}

pub fn pair(rng: &mut Rng) -> String {
    format!("{}-{}", word(rng), word(rng))
}

pub fn title(rng: &mut Rng) -> String {
    format!("{} the {} {}", rng.pick(VERBS), word(rng), word(rng))
}

pub fn branch(rng: &mut Rng) -> String {
    format!("{}/{}", rng.pick(BRANCH_KINDS), pair(rng))
}

/// Relative to a project's root, with `/` between parts.
pub fn file(rng: &mut Rng) -> String {
    format!(
        "{}/{}/{}/{}_{}.{}",
        rng.pick(FOLDERS),
        word(rng),
        rng.pick(FOLDERS),
        word(rng),
        word(rng),
        rng.pick(EXTENSIONS)
    )
}

pub fn program(rng: &mut Rng) -> String {
    let mut ranks = 0;
    let groups: Vec<_> = proportions::PROGRAM_SHARES
        .iter()
        .map(|&(count, share)| {
            let first = ranks;
            ranks += count;
            ((first, count), share)
        })
        .collect();
    let &(first, count) = rng.weighted(&groups).unwrap_or(&(0, 1));
    let rank = first + rng.below(count);
    match PROGRAMS.get(rank) {
        Some(program) => (*program).to_owned(),
        None => format!("tool-{rank}"),
    }
}

pub fn mcp_tool(rng: &mut Rng) -> (&'static str, &'static str) {
    MCP_TOOLS
        .get(rng.skewed_below(MCP_TOOLS.len()))
        .copied()
        .unwrap_or(("docs", "search"))
}
