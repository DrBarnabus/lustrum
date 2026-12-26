use proptest::{collection::vec, prelude::*, sample::select};

use super::*;

fn assert_descriptors(shell: Shell, expected: &[(&str, &str)]) {
    for (command, descriptor) in expected {
        assert_eq!(shell.describe(command), *descriptor, "{command:?}");
    }
}

fn assert_unclear(shell: Shell, commands: &[&str]) {
    for command in commands {
        assert_eq!(shell.describe(command), shell.name(), "{command:?}");
    }
}

#[test]
fn a_known_program_keeps_its_subcommand() {
    let commands = [
        ("cargo build", "cargo build"),
        ("cargo build --release -p pears", "cargo build"),
        ("cargo +nightly -q fmt", "cargo fmt"),
        ("git status", "git status"),
        ("git\tstatus;ls", "git status"),
        ("git log|head", "git log"),
        ("git diff >pears.diff", "git diff"),
        ("git -C ../orchard --no-pager log -5", "git log"),
        ("git -c user.name='Ann Orchard' commit -m 'Add pears'", "git commit"),
        ("git --git-dir=../orchard/.git status", "git status"),
        ("/usr/bin/git status", "git status"),
        ("git.exe status", "git status"),
        (
            "git --exec-path=/srv/git --no-advice --no-lazy-fetch status",
            "git status",
        ),
        ("rustup +nightly show", "rustup show"),
        ("terraform -chdir=infra plan", "terraform plan"),
        ("gh skill install pears", "gh skill"),
        ("npm add pears", "npm add"),
        ("npm run pick-pears", "npm run"),
        ("npm --prefix web ci", "npm ci"),
        ("pnpm --filter orchard test", "pnpm test"),
        ("yarn workspace orchard add pears", "yarn workspace"),
        ("bun install", "bun install"),
        ("dotnet test Orchard.sln", "dotnet test"),
        ("docker compose up -d", "docker compose"),
        ("docker-compose -f pears.yml up", "docker-compose up"),
        ("kubectl -n orchard get pods", "kubectl get"),
        ("gh pr create --draft", "gh pr"),
        ("go test ./...", "go test"),
        ("pip3 install pears", "pip3 install"),
        ("uv run pick.py", "uv run"),
    ];
    assert_descriptors(Bash, &commands);
    assert_descriptors(PowerShell, &commands);
}

#[test]
fn any_other_word_after_a_program_is_left_out() {
    let commands = [
        ("just pick-pears", "just"),
        ("make pears", "make"),
        ("yarn pick-pears", "yarn"),
        ("cargo pick-pears", "cargo"),
        ("cargo --unknown build", "cargo"),
        ("git --unknown status", "git"),
        ("git -C", "git"),
        ("git --exec-path status", "git"),
        ("git --no-pager=pears status", "git"),
        ("terraform -chdir infra plan", "terraform"),
        ("git 'status'", "git"),
        ("git status\"pears\"", "git"),
        ("git $PEARS status", "git"),
        ("git # status", "git"),
        ("git; status", "git"),
        ("git >pears status", "git"),
        ("rg status", "rg"),
        ("python3.12 -m pears", "python3.12"),
        ("./scripts/pick.sh pears", "pick.sh"),
        ("C:/tools/pick pears", "pick"),
        ("ls", "ls"),
    ];
    assert_descriptors(Bash, &commands);
    assert_descriptors(PowerShell, &commands);
}

#[test]
fn quotes_escapes_and_expansions_hide_nothing_after_them() {
    assert_descriptors(
        Bash,
        &[
            (r"cd my\ orchard && ls", "ls"),
            ("cd orch\\\nard && ls", "ls"),
            (r#"cd "my \"old\" orchard" && ls"#, "ls"),
            (r"cd 'orchard\' && ls", "ls"),
            ("cd 'pears $ `plums`' && ls", "ls"),
            ("PEARS=$? ls", "ls"),
        ],
    );
    assert_descriptors(
        PowerShell,
        &[
            ("cd \"my `\"old`\" orchard\"; ls", "ls"),
            ("cd 'orchard`'; ls", "ls"),
            ("cd 'pears $ plums'; ls", "ls"),
            ("cd \"$(Get-Location)/pears\"; ls", "ls"),
            ("Set-Location -Path orchard; ls", "ls"),
        ],
    );
}

#[test]
fn a_word_that_starts_with_a_digit_is_a_program_in_bash_but_can_be_a_number_in_powershell() {
    assert_descriptors(Bash, &[("7z x pears.7z", "7z")]);
    assert_unclear(PowerShell, &["7kb"]);
}

#[test]
fn bash_preparations_and_wrappers_are_skipped() {
    let commands = [
        ("cd orchard && cargo test", "cargo test"),
        ("cd \"/srv/my orchard\"; ls", "ls"),
        ("cd ~/orchard 2>/dev/null && ls", "ls"),
        ("cd orchard >/dev/null 2>&1\nls", "ls"),
        ("cd orchard && \\\n  cargo test", "cargo test"),
        ("cd /srv/obstgärten && ls", "ls"),
        ("# Pick the pears\n\n  # and plums\ncargo run", "cargo run"),
        ("set -euo pipefail\ncd orchard # here\ngit pull", "git pull"),
        ("export PEARS=3 && cargo run", "cargo run"),
        ("PEARS=3 PLUMS='4 5' cargo run", "cargo run"),
        ("PEARS=\"$HOME/pears\"; ls \"$PEARS\"", "ls"),
        ("ROOT=$(git rev-parse --show-toplevel) && ls", "ls"),
        ("PEARS+=${HOME}; ls", "ls"),
        ("timeout 60 cargo test", "cargo test"),
        ("timeout -k 5 --signal=KILL 1.5m cargo test", "cargo test"),
        ("time -p cargo bench", "cargo bench"),
        ("PEARS=3 time nice -n 10 nohup cargo build", "cargo build"),
        ("env -u PLUMS PEARS=3 cargo run", "cargo run"),
        ("/usr/bin/env cargo run", "cargo run"),
        ("cd orchard>/dev/null; ls>pears", "ls"),
        ("/usr/bin/cd orchard; ls", "cd"),
        ("sudo -u ann -E PEARS=3 apt-get -y install pears", "apt-get install"),
    ];
    assert_descriptors(Bash, &commands);
}

#[test]
fn powershell_preparations_are_skipped() {
    let commands = [
        ("cd orchard; cargo test", "cargo test"),
        (
            "Set-Location 'C:\\my orchard'\r\nGet-ChildItem -Recurse",
            "Get-ChildItem",
        ),
        ("push-location \"$HOME\\orchard\" >$null; git pull", "git pull"),
        ("# Pick the pears\r\ncargo run", "cargo run"),
        ("$env:PEARS = '3'; cargo run", "cargo run"),
        ("$env:PEARS=\"3\"\ncargo run", "cargo run"),
        ("$pears = 3; $plums = $pears; cargo run", "cargo run"),
        ("cd `\r\n  orchard; ls", "ls"),
        ("& git status", "git status"),
        ("& C:\\tools\\pick.exe pears", "pick"),
        (".\\pick.ps1 -Kind pears", "pick.ps1"),
        ("sudo cargo run", "sudo"),
        ("cd orchard 2>$null; ls 2>&1", "ls"),
        ("cd 'Ann''s orchard'; ls", "ls"),
        ("cd $env:USERPROFILE\\orchard; ls", "ls"),
        ("\\cd orchard; ls", "cd"),
        ("git status>pears", "git"),
    ];
    assert_descriptors(PowerShell, &commands);
}

#[test]
fn a_command_that_a_string_holds_is_never_read() {
    let commands = [
        ("bash -c 'cargo build'", "bash"),
        ("sh -c \"git status\"", "sh"),
        ("eval 'git status'", "eval"),
        ("ssh orchard git status", "ssh"),
        ("echo pears | git commit -F -", "echo"),
    ];
    assert_descriptors(Bash, &commands);
    assert_descriptors(PowerShell, &[("powershell -Command 'git status'", "powershell")]);
}

#[test]
fn anything_but_a_simple_command_is_unclear() {
    let commands = [
        "",
        " \n ",
        "# Pick the pears",
        "cd orchard",
        "cd orchard || ls",
        "cd orchard | ls",
        "for pear in 1 2; do ls; done",
        "while true; do ls; done",
        "if true; then ls; fi",
        "(cd orchard && ls)",
        "{ ls; }",
        "| ls",
    ];
    assert_unclear(Bash, &commands);
    assert_unclear(PowerShell, &commands);
    assert_unclear(
        Bash,
        &[
            "! ls",
            "[ -f pears ] && ls",
            "[[ -f pears ]] && ls",
            "((1 + 1))",
            "case pears in *) ls;; esac",
            "cd orchard & ls",
            "pick() { ls; }; pick",
            "function pick { ls; }",
            "PEARS=3",
            "PEARS=(3 4) ls",
            "PEARS[0]=3 ls",
            "time (ls)",
            "timeout ls",
            "timeout --unknown 5 ls",
            "timeout pears ls",
            "timeout 5x ls",
            "1PEARS=3 ls",
            "timeout 5 PEARS=3 ls",
            "env -S 'ls pears'",
            "sudo --unknown ls",
            "sudo cd orchard",
            "nice -10 ls",
        ],
    );
    assert_unclear(
        PowerShell,
        &[
            "ForEach ($pear in 1..2) { ls }",
            "try { ls } catch { ls }",
            "$pears = ls; git status",
            "$pears =\nls",
            "$pears = $plums =\nls",
            "$pears = 'a' + 'b'; ls",
            "$pears.Count = 3; ls",
            "$pears | ls",
            "$pears",
            "'pears' | ls",
            "cd pears,\r\nplums; ls",
            "[Console]::Beep()",
            "@('pears') | ls",
            "<# pears #> ls",
            "5kb",
            "-not $pears",
        ],
    );
}

#[test]
fn a_program_that_is_not_a_plain_word_is_unclear() {
    let commands = [
        "$PEARS build",
        "${PEARS} build",
        "$(cat pears) build",
        "\"cargo\" build",
        "'cargo' build",
        "car'go' build",
        "car\"go\" build",
        "car$PEARS build",
        "\"$PEARS/cargo\" build",
        "https://ann:pears@example.com/orchard",
        "ann:pears",
        "1:/tools/pick",
        "ann@pears",
        "--pears",
        ">pears cargo build",
        "<pears cargo build",
        "саrgo build",
        "cargo\u{a0}build",
        "cargo\u{200b} build",
        "\u{feff}cargo build",
        "cargo\0 build",
        "\u{1b}[31mcargo build",
        "car\u{8}go build",
    ];
    assert_unclear(Bash, &commands);
    assert_unclear(PowerShell, &commands);
    assert_unclear(
        Bash,
        &[
            "\\cargo build",
            "car\\\ngo build",
            "`cat pears` build",
            "2>pears cargo",
            "~pears",
            "ls\r\n",
        ],
    );
    assert_unclear(
        PowerShell,
        &["`cargo build", "car`\ngo build", "& 'C:\\pick.exe' pears", "& $pears"],
    );
}

#[test]
fn a_program_that_looks_like_a_secret_is_unclear() {
    let secrets = [
        "AKIAZEBRAZEBRA7ZEBRA",
        "ghp_a1B2c3D4e5F6g7H8i9J0",
        "sk-ant-api03-a1B2c3D4e5F6",
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2ln",
        "9f86d081884c7d65",
        "00000000-0000-4000-8000-000000000001",
        "4111111111111111",
        "pearspearspearspearspearspearspears",
        "ZEBRAZEBRA",
        "k7Qx2Wm9Zp",
    ];
    assert_unclear(Bash, &secrets);
    assert_unclear(PowerShell, &secrets);
    let names = [
        "x86_64-w64-gcc",
        "Get-NetIPConfiguration",
        "VBoxManage",
        "sha256sum",
        "g++",
        "MSBuild",
    ];
    for name in names {
        assert_eq!(Bash.describe(name), name);
    }
}

#[test]
fn text_that_could_hide_a_command_is_unclear() {
    assert_unclear(
        Bash,
        &[
            "cd orchard <<PEARS\npick\nPEARS\nls",
            "cat='",
            "cd 'orchard; pick",
            "cd \"orchard; pick",
            "PEARS=$(case 1 in 1) pick;; esac) ls",
            "PEARS=$(echo ')' ; pick) ls",
            "PEARS=$(echo # )\npick) ls",
            "PEARS=$((1 + 1)) ls",
            "PEARS=`pick` ls",
            "PEARS=\"`pick`\" ls",
            "PEARS=${PLUMS:-$(pick)} ls",
            "PEARS=$'a\\'b; pick' ls",
            "cd <(pick); ls",
            "cd orchard\u{a0}; ls",
            "cd 'orchard\0'; ls",
            "cd \"orchard\\\u{7}\"; ls",
        ],
    );
    assert_unclear(
        PowerShell,
        &[
            "cd @'\npick\n'@; ls",
            "cd 'orchard\u{2019}; pick '; ls",
            "cd \u{201c}orchard; pick\u{201d}; ls",
            "cd orchard <# ; #>; ls",
            "cd (pick); ls",
            "cd { pick }; ls",
            "cd orchard`\r\n pick; ls",
            "cd \"orchard`\npick\"; ls",
            "$pears = \"$(pick 'a)')\"; ls",
            "cd --% orchard ; pick",
            "cd -Path`\"orchard; pick \ny`\"",
            "cd orchard>#\"\npick \"",
            "$pears = $plums::\npick",
            "$pears = $plums:\npick",
            "$pears = \"$(pick --% )\"; pick\n)\"; ls",
            "cd $pears::\npick",
            "cd $pears.\npick",
            "cd 'orchard'.\npick",
            "cd -Path:\npick",
            "cd orchard >\npick",
            "cd :a\"orchard\"\npick \"",
            "ls>pears",
            "&\npick",
        ],
    );
}

#[test]
fn a_very_long_command_is_read_to_its_end() {
    let long = "pears ".repeat(200_000);
    let commands = [
        (format!("cd '{long}' && git status"), "git status"),
        (format!("PEARS=\"{long}\" git status"), "git status"),
        (format!("# {long}\ngit status"), "git status"),
        (format!("git status {long}"), "git status"),
        ("cd a\n".repeat(1_500_000) + "ls", "ls"),
        ("cd ".to_owned() + &"a ".repeat(4_000_000) + "; ls", "ls"),
        ("sudo ".repeat(500_000) + "ls", "ls"),
        ("PEARS=".to_owned() + &"\"$(".repeat(100_000), "Bash"),
        ("(".repeat(100_000), "Bash"),
        ("a".repeat(1_000_000), "Bash"),
    ];
    for (command, descriptor) in commands {
        assert_eq!(Bash.describe(&command), descriptor);
    }
}

/// Could be the name of a program, so only its place in the command keeps it out.
const SECRET: &str = "zebra";

const BASH_BEFORE: &[&str] = &[
    "# zebra\n",
    "cd zebra && ",
    "cd 'x; zebra' ; ",
    "cd \"x && zebra\"\n",
    "cd x\\;zebra\n",
    "cd x # ; zebra\n",
    "cd x >zebra; ",
    "cd \\\nzebra\n",
    "cd <<zebra\nzebra\nzebra\n",
    "export X=zebra; ",
    "set -- zebra; ",
    "X=zebra ",
    "X=zebra; ",
    "X='1 zebra' ",
    "X=\"1 $zebra zebra\" ",
    "X=\"$(zebra zebra)\" ",
    "X=$(zebra; zebra) && ",
    "X=$(zebra ')' zebra) ",
    "X=${zebra:-zebra} ",
    "X=(zebra zebra) ",
    "X=`zebra zebra` ",
    "zebra=1 ",
    "time ",
    "timeout -s zebra 5 ",
    "env -u zebra X=zebra ",
    "sudo -u zebra -p 'x zebra' ",
    "sudo --user=zebra ",
    "sudo --zebra zebra ",
    "nohup ",
    "$zebra ",
    "$(zebra) ",
    "`zebra`; ",
    "\"zebra\" ",
    "'zebra' ",
    "\\zebra ",
    ">zebra ",
    "<<<zebra ",
    "zebra() { zebra; }; ",
    "for zebra in zebra; do zebra; done; ",
    "[ zebra = zebra ] && ",
    "zebra/",
    "zebra: ",
];

const POWERSHELL_BEFORE: &[&str] = &[
    "# zebra\r\n",
    "<# zebra #> ",
    "cd zebra; ",
    "cd 'x; zebra'; ",
    "cd \"x; zebra\"\r\n",
    "cd \"x`\"; zebra\"\n",
    "cd x # ; zebra\n",
    "cd x >zebra; ",
    "cd `\r\nzebra\n",
    "cd x,\nzebra; ",
    "cd @'\nzebra\n'@; ",
    "cd \u{201c}x; zebra\u{201d}; ",
    "Set-Location -Path zebra; ",
    "$zebra = 1; ",
    "$zebra; ",
    "$env:X = 'zebra'; ",
    "$env:X=\"1 $zebra zebra\"; ",
    "$x = \"$(zebra)\"\n",
    "$x = zebra zebra; ",
    "$x = @{ zebra = 'zebra' }; ",
    "$x =\nzebra; ",
    "cd --% x ; ",
    "cd --% x ; zebra\n",
    "cd -Path`\"x; zebra \ny`\"; ",
    "cd -Path`\"x; ",
    "cd a>#\"\nzebra \"; ",
    "$x = $y::\nzebra; ",
    "$x = $y::\n",
    "$x = \"$(zebra --% )\"; zebra\n)\"; ",
    "cd $x::\nzebra; ",
    "cd $x.\nzebra; ",
    "cd 'x'.\nzebra; ",
    "cd -Path:\nzebra; ",
    "cd :a\"x\"\nzebra \"; ",
    "cd x |\nzebra; ",
    "&\nzebra; ",
    "& ",
    "& 'zebra' ",
    "& $zebra ",
    "& { zebra } ",
    "'zebra' | ",
    "`zebra ",
    "if ($zebra) { zebra }; ",
    "zebra\\",
    ".\\zebra/",
    "zebra: ",
];

const AFTER: &[&str] = &[
    " zebra",
    " status zebra",
    " --zebra",
    " --zebra=zebra",
    " -C zebra",
    " -c zebra=zebra",
    " --config=zebra",
    " +zebra",
    " 'zebra'",
    " \"zebra $(zebra)\"",
    " $zebra",
    " https://zebra:zebra@zebra.example/zebra",
    " <<zebra\nzebra\nzebra",
    "\"zebra\"",
    "$zebra",
    ":zebra",
    ">zebra",
    " 2>zebra",
    " build",
    " # zebra",
    "; zebra",
    " && zebra",
    " | zebra",
    "\nzebra",
    "\u{a0}zebra",
];

const PROGRAMS: &[&str] = &[
    "cargo",
    "git",
    "docker",
    "npm",
    "just",
    "ls",
    "./pick.sh",
    "/usr/bin/git",
    "python3",
];

fn shells() -> impl Strategy<Value = Shell> {
    select(&[Bash, PowerShell])
}

fn commands_around_a_program() -> impl Strategy<Value = (Shell, String)> {
    let around = |(shell, before): (Shell, &'static [&'static str])| {
        (vec(select(before), 0..5), select(PROGRAMS), vec(select(AFTER), 0..5))
            .prop_map(move |(before, program, after)| (shell, before.concat() + program + &after.concat()))
    };
    select(&[(Bash, BASH_BEFORE), (PowerShell, POWERSHELL_BEFORE)]).prop_flat_map(around)
}

fn any_command() -> impl Strategy<Value = String> {
    let marks = select(&[
        " ", " ", " ", "\n", "\r\n", "\t", ";", "&&", "||", "|", "&", "'", "\"", "`", "\\", "$", "$(", "(", ")", "{",
        "}", "<<", ">", "#", "=", "+", "-", "/", "\0", "\u{a0}", "\u{201d}", "é",
    ]);
    let words = select(&[
        "cd", "cargo", "build", "git", "status", "timeout", "5", "env", "sudo", "X=1", "$x = 1", "for", "zebra",
    ]);
    vec(prop_oneof![marks, words], 0..20).prop_map(|parts| parts.concat())
}

/// Whether it is the shell's name, or a likely program that the command names, with a known subcommand if any.
fn is_allowed(shell: Shell, command: &str, descriptor: &str) -> bool {
    let (program, subcommand) = match descriptor.split_once(' ') {
        Some((program, subcommand)) => (program, Some(subcommand)),
        None => (descriptor, None),
    };
    let is_word = |word: &str| {
        command
            .split(|character: char| character.is_whitespace() || ";&|<>/\\".contains(character))
            .any(|part| part == word || part.strip_suffix(".exe") == Some(word))
    };
    let is_known =
        |word: &str| is_word(word) && options::program(program).is_some_and(|program| program.has_subcommand(word));
    descriptor == shell.name() || is_plausible_name(program) && is_word(program) && subcommand.is_none_or(is_known)
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, cases: 4096, ..ProptestConfig::default() })]

    #[test]
    fn nothing_but_the_program_and_its_subcommand_gets_through((shell, command) in commands_around_a_program()) {
        let descriptor = shell.describe(&command);

        prop_assert!(!descriptor.contains(SECRET), "{descriptor}");
        prop_assert!(is_allowed(shell, &command, &descriptor), "{descriptor}");
    }

    #[test]
    fn a_descriptor_always_has_an_allowed_form(shell in shells(), command in any_command(), text: String) {
        for command in [command, text] {
            let descriptor = shell.describe(&command);
            prop_assert!(is_allowed(shell, &command, &descriptor), "{descriptor}");
        }
    }
}
