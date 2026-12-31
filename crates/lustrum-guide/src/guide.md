# Lustrum

`lustrum` reports where the time, tokens and money of coding agent sessions went, from their session files on this machine. It only counts, and never calls a model.

Use it when you are asked about usage, cost or efficiency. Don't check yourself unprompted, because reading the answer spends the user's tokens.

## Your session

`lustrum session` answers in one call what your own session has cost: tokens, context size, tool calls with the 5 slowest and the 5 largest at most, each subagent, and findings. In a subagent, it means the parent's whole session. `lustrum session ID` asks about another.

Findings come from fixed rules, which the output describes. A cost on one is the most that could have been saved, so say "at most".

A cache is kept for 5 minutes or an hour after its last use, depending on how it was written. A low cache hit says how many of its messages began longer than that after the one before them began (`after_5m_lifetime` and `after_1h_lifetime` in JSON). That time includes long answers and tool calls, and needn't be the cause. Zeros in both fields can also mean that no earlier write to the cache is known.

`lustrum findings --since 7d --project .` lists them for many sessions, under each session's ID, those with the most important finding first, with `report`'s options. Before them, `by rule` (`by_rule` in JSON) adds up all findings of each rule, listed or not: how many, in how many sessions, and at most how much was avoidable. A session can count for several rules. `without a price` is how many aren't in that cost. Each is shown and counted whole, so a cost can be more than was spent in that period or under that filter. At most 100 are listed, whatever `--limit` says, and the same goes for findings in `session` and the lists in `status`. `lustrum findings --session ID` is one session's.

## Commands

A background service answers them, and they start it if needed. Piped output is compact. Add `--json` only to parse it: there, `is_complete` beside a `total` is `false` if `items` has fewer than that, and a `descriptor` is `null` with `is_descriptor_known` `false` for a shell command that isn't known. Lists show 10 rows, and `--limit` changes that. `--help` after a command explains its options.

Exit codes: 0 success, even if nothing matched; 1 unexpected failure; 2 invalid arguments; 3 the service couldn't be reached or started, for example over a broken `config.toml`; 4 something you named wasn't found. The error's text says what to do.

- `lustrum status`: what is wrong, how far each source is imported, whether there is a newer Lustrum, and the folders. Upgrade only if asked.
- `lustrum reindex --source wsl --since 7d`: reads session files again, all of them without options. It returns at once, and `status` shows when it ends.
- `lustrum prices list`: what each model costs.
- `lustrum prices update`: downloads newer prices. It uses the network, so run it only if asked.
- `lustrum service start|stop|restart`: controls the service.
- `lustrum service enable|disable`: whether it starts at login.
- `lustrum guide`: prints this text.
- `lustrum skill print|install|uninstall`: the skill that tells agents when to use Lustrum, one file for every system. `install` and `uninstall` mean every source, or one, as in `lustrum skill install --source wsl` and `lustrum skill uninstall --source wsl`. They write to the agent's own folder, so run them only if asked.

## Reports

`lustrum report --by day|project|branch|model|tool|skill|subagent|session` adds up usage, per row and in total. By session, rows have the ID for `lustrum session`, and count only what the options choose. Tools are ordered by calls, days by date, and the rest by cost. `--limit` cuts off the last rows, or the earliest days. By day, only `--json` has the days without usage. By tool, it shows calls, failures, times and result sizes, but no cost, because one message can call several tools.

```sh
lustrum report --by day --since 2026-12-21 --until 2026-12-27 --project .   # this project last week
lustrum report --by tool --since today --limit 100   # slow and failing tools, rarely used ones too
```

`lustrum tool NAME --calls slowest|failed|denied|largest --descriptor "cargo build"` shows one tool of `report --by tool`, with the same options: its times, its descriptors (commands, files and the like) by total time, and its slowest or other calls. An empty descriptor means the `(not known)` commands of a shell, and the calls shown as `-` of any other tool. Shell calls shown as `-` had no command, and can't be chosen. At most 100 of each are listed.

`--since` and `--until` take `today`, `7d`, `30d`, `all` or `YYYY-MM-DD`, and cover `30d` to `today` unless given. Days are local, both ends count, and `7d` is today and the six days before. `--project` (name or path), `--branch`, `--worktree`, `--model` and `--source` narrow it, and each can be repeated.

## Metrics

- **Input:** tokens neither read from the cache nor written to it. **Output** includes thinking. **Total:** input + cache read + cache write (5-minute and 1-hour) + output.
- **Context size:** input + cache read + cache write of the last step of a thread's latest message. A thread is the main agent or one subagent.
- **Cache hit rate:** cache read / (input + cache read + cache write).
- **Cost:** US dollars at API list prices, at the date of each call. It isn't what a subscription bills. **Unpriced** usage has no known price. It is counted apart, in tokens, and no cost includes it.
- **Active time:** when the main agent or any subagent was working, with overlaps counted once, so rows can add up to more than the total.
- **Tool time:** from a call's start to its result. One marked `*`, or `may_include_waiting` in JSON, may include waiting for permission or earlier calls. p50 and p95 are percentiles. `report --by tool` also has `exact calls`, `exact p50` and `exact p95` (in JSON `exactly_timed_calls`, `exact_p50_ms`, `exact_p95_ms`): only the exactly timed calls, whose times include no waiting for permission or earlier calls. A tool that asks a person still waits for the answer.
- **Failure rate:** failed / (succeeded + failed) calls. Denied calls are counted apart.

## Configuration

`config.toml` in the configuration folder, which `lustrum status` shows. Edit it only if asked. It takes effect within seconds, or a minute after it stops naming a source.

```toml
[[source]]            # a folder to collect from
name = "default"      # unique. Another name is another source
path = "~/.claude"    # absolute, or starting with ~/

[[source]]
name = "wsl"
path = '\\wsl.localhost\Ubuntu\home\me\.claude'
mode = "poll"         # auto (default), watch or poll

[updates]
check = true          # false stops asking GitHub every day for a newer Lustrum

[prices]
auto_update = false   # true downloads newer prices every day

[prices.models."claude-example"]   # your own price, before any other
input = 5.0           # dollars per million tokens. input and output are required
output = 25.0
cache_read = 0.5      # a call that needs a rate you leave out is unpriced
cache_write_5m = 6.25
cache_write_1h = 10.0
web_search = 0.01     # dollars per search
from = 2026-12-01     # without it, all dates. Several prices: [[prices.models."claude-example"]]
```

Without any `[[source]]`, the only source is `default`, which is `CLAUDE_CONFIG_DIR` or `~/.claude`. Once you list one, list them all, and keep the name `default` for that folder. A price of your own replaces all that Lustrum knows about the model from that date, including its rates for long contexts, fast mode and regions.

## WSL

A Linux program inside WSL can't reach a Lustrum that runs on Windows. Inside WSL, run `lustrum.exe` in place of `lustrum`, for example `lustrum.exe guide`. That needs `~/.local/bin` of Windows on the Windows `PATH`. Only if `lustrum.exe` isn't found, run `lustrum`. WSL doesn't hand variables to Windows programs, so give your session's ID: `lustrum.exe session "$CLAUDE_CODE_SESSION_ID"`.

## Sandbox

A sandbox can keep `lustrum` from reaching the service (exit code 3). Then ask the user to exclude it. In Claude Code, that is in a settings file such as `~/.claude/settings.json`:

```json
{ "sandbox": { "excludedCommands": ["lustrum *"] } }
```

Inside WSL, the pattern names `lustrum.exe` instead. Then run `lustrum` by itself and by its name: a line with `cd`, a pipe, a redirection to a file, `$(...)` or another command stays in the sandbox.
