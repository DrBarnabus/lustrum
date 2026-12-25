/// Options that come before a subcommand, or before the program that a wrapper runs. Every list is split by spaces.
/// An option in `alone` that ends in an equals sign has a value, which can't be the next word.
pub struct Options {
    alone: &'static str,
    with_value: &'static str,
}

impl Options {
    pub fn takes_next_word(&self, option: &str) -> bool {
        is_listed(self.with_value, option)
    }

    /// Whether the word is an option that takes no value, or that holds it after an equals sign.
    pub fn is_complete(&self, word: &str) -> bool {
        let has_known_value = word.split_inclusive('=').next().is_some_and(|option| {
            let is_long = option.starts_with("--");
            let takes_value = option.strip_suffix('=').is_some_and(|name| self.takes_next_word(name));
            is_listed(self.alone, option) || is_long && takes_value
        });
        is_listed(self.alone, word) || has_known_value
    }
}

pub struct Wrapper {
    name: &'static str,
    pub options: Options,
    pub takes_duration: bool,
    pub takes_assignments: bool,
}

pub fn wrapper(name: &str) -> Option<&'static Wrapper> {
    WRAPPERS.iter().find(|wrapper| wrapper.name == name)
}

pub struct Program {
    names: &'static str,
    pub options: Options,
    subcommands: &'static str,
}

impl Program {
    pub fn has_subcommand(&self, word: &str) -> bool {
        is_listed(self.subcommands, word)
    }
}

pub fn program(name: &str) -> Option<&'static Program> {
    PROGRAMS.iter().find(|program| is_listed(program.names, name))
}

fn is_listed(list: &str, word: &str) -> bool {
    list.split_ascii_whitespace().any(|listed| listed == word)
}

const WRAPPERS: &[Wrapper] = &[
    Wrapper {
        name: "env",
        options: Options {
            alone: "- -i --ignore-environment",
            with_value: "-C --chdir -u --unset",
        },
        takes_duration: false,
        takes_assignments: true,
    },
    Wrapper {
        name: "nice",
        options: Options {
            alone: "",
            with_value: "-n --adjustment",
        },
        takes_duration: false,
        takes_assignments: false,
    },
    Wrapper {
        name: "nohup",
        options: Options {
            alone: "",
            with_value: "",
        },
        takes_duration: false,
        takes_assignments: false,
    },
    Wrapper {
        name: "sudo",
        options: Options {
            alone: "-A -b -E -H -n -S",
            with_value: "-D --chdir -g --group -p --prompt -u --user",
        },
        takes_duration: false,
        takes_assignments: true,
    },
    Wrapper {
        name: "time",
        options: Options {
            alone: "-p",
            with_value: "",
        },
        takes_duration: false,
        takes_assignments: true,
    },
    Wrapper {
        name: "timeout",
        options: Options {
            alone: "--foreground --preserve-status -v --verbose",
            with_value: "-k --kill-after -s --signal",
        },
        takes_duration: true,
        takes_assignments: false,
    },
];

const PROGRAMS: &[Program] = &[
    Program {
        names: "apt apt-get",
        options: Options {
            alone: "-q -qq -y --yes",
            with_value: "-o --option",
        },
        subcommands: "autoremove clean install list purge remove search show update upgrade",
    },
    Program {
        names: "brew",
        options: Options {
            alone: "-q --quiet -v --verbose",
            with_value: "",
        },
        subcommands: "bundle cleanup doctor info install link list outdated reinstall search services tap uninstall update \
                      upgrade",
    },
    Program {
        names: "bun",
        options: Options {
            alone: "-b --bun --silent",
            with_value: "--cwd",
        },
        subcommands: "add audit build create exec init install link outdated patch pm publish remove repl run test unlink \
                      update upgrade why x",
    },
    Program {
        names: "cargo",
        options: Options {
            alone: "--frozen --locked --offline -q --quiet -v --verbose -vv",
            with_value: "-C --color --config -Z",
        },
        subcommands: "add audit b bench binstall build c check clean clippy d deny doc expand fetch fix flamegraph fmt \
                      generate-lockfile hack info init insta install llvm-cov locate-project login machete metadata miri \
                      mutants new nextest outdated owner package pkgid publish r remove report rm run rustc rustdoc \
                      search semver-checks t test tree uninstall update vendor version watch xtask yank zigbuild",
    },
    Program {
        names: "deno",
        options: Options {
            alone: "-q --quiet",
            with_value: "",
        },
        subcommands: "add bench cache check compile coverage deploy doc eval fmt info init install jupyter lint outdated \
                      publish remove repl run serve task test types uninstall upgrade",
    },
    Program {
        names: "docker podman",
        options: Options {
            alone: "-D --debug --tls --tlsverify",
            with_value: "--config -c --context -H --host -l --log-level",
        },
        subcommands: "attach build builder buildx commit compose container context cp create diff events exec export \
                      history image images import info inspect kill load login logout logs manifest network pause plugin \
                      port ps pull push rename restart rm rmi run save scout search secret service stack start stats stop \
                      swarm system tag top unpause update version volume wait",
    },
    Program {
        names: "docker-compose",
        options: Options {
            alone: "--verbose",
            with_value: "--ansi --env-file -f --file --profile --project-directory -p --project-name",
        },
        subcommands: "build config cp create down events exec images kill logs ls pause port ps pull push restart rm run \
                      start stop top unpause up version watch",
    },
    Program {
        names: "dotnet",
        options: Options {
            alone: "-d --diagnostics",
            with_value: "",
        },
        subcommands: "add build build-server clean dev-certs ef format help list msbuild new nuget pack package publish \
                      reference remove restore run sdk sln solution store test tool user-secrets vstest watch workload",
    },
    Program {
        names: "gh",
        options: Options {
            alone: "",
            with_value: "-R --repo",
        },
        subcommands: "agent-task alias api attestation auth browse cache codespace completion config copilot discussion \
                      extension gist gpg-key issue label licenses org pr preview project release repo ruleset run search \
                      secret skill ssh-key status variable workflow",
    },
    Program {
        names: "git",
        options: Options {
            alone: "--bare --exec-path= --literal-pathspecs --no-advice --no-lazy-fetch --no-optional-locks --no-pager \
                    --no-replace-objects -p -P --paginate",
            with_value: "-C -c --config-env --git-dir --namespace --work-tree",
        },
        subcommands: "add am apply archive bisect blame branch bundle cat-file check-attr check-ignore checkout cherry \
                      cherry-pick clean clone commit commit-tree config count-objects describe diff diff-index diff-tree \
                      fetch filter-branch for-each-ref format-patch fsck gc grep hash-object help init interpret-trailers \
                      lfs log ls-files ls-remote ls-tree maintenance merge merge-base merge-file merge-tree mergetool mv \
                      notes prune pull push range-diff read-tree rebase reflog remote repack replace rerere reset restore \
                      rev-list rev-parse revert rm shortlog show show-ref sparse-checkout stash status submodule subtree \
                      switch symbolic-ref tag update-index update-ref verify-commit verify-pack verify-tag version \
                      whatchanged worktree write-tree",
    },
    Program {
        names: "go",
        options: Options {
            alone: "",
            with_value: "-C",
        },
        subcommands: "build clean doc env fix fmt generate get install list mod run telemetry test tool version vet work",
    },
    Program {
        names: "helm",
        options: Options {
            alone: "--debug",
            with_value: "--kube-context --kubeconfig -n --namespace",
        },
        subcommands: "create dependency diff get history install lint list package plugin pull push registry repo rollback \
                      search show status template test uninstall upgrade version",
    },
    Program {
        names: "kubectl",
        options: Options {
            alone: "--insecure-skip-tls-verify",
            with_value: "--as --cluster --context --kubeconfig -n --namespace --request-timeout -s --server --token --user",
        },
        subcommands: "annotate api-resources api-versions apply attach auth autoscale certificate cluster-info config \
                      cordon cp create debug delete describe diff drain edit events exec explain expose get kustomize \
                      label logs patch port-forward proxy replace rollout run scale set taint top uncordon version wait",
    },
    Program {
        names: "npm",
        options: Options {
            alone: "-s --silent -ws --workspaces",
            with_value: "--loglevel --prefix -w --workspace",
        },
        subcommands: "access add audit cache ci config create dedupe deprecate diff dist-tag doctor exec explain fund i \
                      init install link list login ls outdated pack ping pkg prune publish query rebuild remove restart \
                      rm root run run-script search start stop t test uninstall unpublish update version view whoami",
    },
    Program {
        names: "pip pip3",
        options: Options {
            alone: "--disable-pip-version-check -q --quiet -v --verbose",
            with_value: "--python",
        },
        subcommands: "cache check config debug download freeze hash index inspect install list lock show uninstall wheel",
    },
    Program {
        names: "pnpm",
        options: Options {
            alone: "-r --recursive -s --silent -w --workspace-root",
            with_value: "-C --dir -F --filter",
        },
        subcommands: "add approve-builds audit config create dedupe deploy dlx exec fetch i import init install licenses \
                      link list ls outdated pack patch prune publish rebuild remove run start store test unlink up update \
                      why",
    },
    Program {
        names: "poetry",
        options: Options {
            alone: "-n --no-interaction -q --quiet",
            with_value: "-C --directory -P --project",
        },
        subcommands: "add build cache check config env init install lock new publish remove run search self show source \
                      sync update version",
    },
    Program {
        names: "rustup",
        options: Options {
            alone: "-q --quiet -v --verbose",
            with_value: "",
        },
        subcommands: "check component default doc override run self set show target toolchain uninstall update which",
    },
    Program {
        names: "terraform tofu",
        options: Options {
            alone: "-chdir=",
            with_value: "",
        },
        subcommands: "apply console destroy fmt force-unlock get graph import init login output plan providers refresh \
                      show state taint test untaint validate version workspace",
    },
    Program {
        names: "uv",
        options: Options {
            alone: "--no-cache --offline -q --quiet -v --verbose",
            with_value: "--cache-dir --color --config-file --directory --project",
        },
        subcommands: "add build cache export format help init lock pip publish python remove run self sync tool tree venv \
                      version",
    },
    Program {
        names: "winget",
        options: Options {
            alone: "",
            with_value: "",
        },
        subcommands: "configure download export import install list pin repair search show source uninstall upgrade",
    },
    Program {
        names: "yarn",
        options: Options {
            alone: "-s --silent",
            with_value: "--cwd",
        },
        subcommands: "add audit cache config constraints create dedupe dlx exec info init install link list outdated pack \
                      patch plugin publish rebuild remove run set test unlink up upgrade version why workspace workspaces",
    },
];
