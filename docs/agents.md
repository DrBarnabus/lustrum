# Agents

An agent can ask Lustrum about its own session, or about any other. It gets the same numbers as you, without a call to a model. But reading the answer uses tokens, so an agent should only ask when you want to know.

`lustrum session` without an ID means the session that it runs in. In a subagent, that is the whole session of its parent. You can ask Claude Code in your own words, such as "what has this session cost so far?", once [the skill](#the-skill) is installed. Without it, name the command.

## The guide

`lustrum guide` prints a short guide for agents: when to use Lustrum, its commands, what the numbers mean, the keys of `config.toml`, and how to use it from WSL or a sandbox.

`lustrumd` also writes it to `AGENTS.md` in the [configuration folder](configuration.md#folders) at every start, so it matches the installed version. That file is Lustrum's, and changes to it are lost. An `AGENTS.md` there that Lustrum didn't write is left as it is.

## The skill

A skill is a short file that an agent finds by itself. Lustrum's tells it to use `lustrum` when you ask about the cost, tokens, time or efficiency of sessions, and never unprompted. It gives the agent no permissions.

Nothing installs it unless you ask, at the question of the [install script](installing.md#installing-a-release) or with these commands:

| Command | |
|---|---|
| `lustrum skill print` | Prints the skill, so that you can read it first |
| `lustrum skill install` | Installs it for every [source](configuration.md#sources), or updates it |
| `lustrum skill uninstall` | Removes it from every source |

`--source NAME` limits `install` and `uninstall` to one source:

```console
$ lustrum skill install --source default
default: installed, C:\Users\me\.claude\skills\lustrum\SKILL.md
```

- **Where it is:** `skills/lustrum/SKILL.md` in the source's folder. Nothing else in that folder is touched, apart from creating `skills` if there is none.
- **When it is updated:** by the [install script](installing.md#upgrading), and removed by the uninstall script. If you replace the programs in another way, run `lustrum skill install` again.
- **What is never replaced or removed:** a `SKILL.md` that Lustrum didn't write or that you have edited since, one that is read-only, and one that is a link. Lustrum knows its own file by a checksum in the last line. The command says what is in the way, does the other sources, and ends with exit code 1. The same goes for a source that can't be reached.
- **Before you take a source out of `config.toml`,** run `lustrum skill uninstall --source NAME`, because Lustrum only knows the sources that are in it.

## Agents in WSL

A Linux program in WSL can't reach a Lustrum that runs on Windows, but WSL can run Windows programs. So an agent there calls `lustrum.exe`:

```sh
lustrum.exe session "$CLAUDE_CODE_SESSION_ID"
```

It has to give its session's ID, because WSL doesn't hand variables to Windows programs. To set this up, on Windows:

1. Put `~/.local/bin` on [the PATH of Windows](installing.md#path), or WSL doesn't find `lustrum.exe`.
2. [Add WSL's folder as a source](configuration.md#wsl), here with the name `wsl`.
3. If you want the skill there, run `lustrum skill install --source wsl`.

The skill is one file for every system. It tells an agent in WSL to call `lustrum.exe`, and `lustrum` only if that isn't found. So you can share it, for example in a dotfiles repository.

**Permission:** Claude Code asks before it runs the command above, even if `Bash(lustrum.exe *)` is allowed, because of the variable in it. A rule with exactly this command allows it: `Bash(lustrum.exe session "$CLAUDE_CODE_SESSION_ID")`.

### If the skills folder in WSL is a link

Windows programs can't follow a link that was made in WSL, as with a dotfiles repository. If `skills`, `skills/lustrum` or `SKILL.md` is one, `install` and `uninstall` change nothing there and say so. Then either

- install the skill on Windows, commit it, and pull it in WSL, or
- run the command that `install` shows, in WSL. It is this one, with the source's own path, and it writes over whatever `SKILL.md` is there:

  ```sh
  skill=$(lustrum.exe skill print) && mkdir -p ~/.claude/skills/lustrum && printf '%s\n' "$skill" > ~/.claude/skills/lustrum/SKILL.md
  ```

An upgrade can't update a skill behind such a link, so do the same again after one.

## Agents in a sandbox

A sandbox can keep `lustrum` from reaching the service, which ends with exit code 3. Then exclude it from the sandbox. In Claude Code, that is in a settings file such as `~/.claude/settings.json`:

```json
{ "sandbox": { "excludedCommands": ["lustrum *"] } }
```

In WSL, write `lustrum.exe *` instead. The agent then has to run `lustrum` by itself. A line with `cd`, a pipe, a redirection to a file, `$(...)` or another command stays in the sandbox.
