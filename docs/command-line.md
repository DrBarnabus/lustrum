# The command line

`lustrum` asks the background service, `lustrumd`, and prints what it answers. `--help` after a command explains its options.

| Command | |
|---|---|
| [`lustrum session`](#one-session) | What one session cost, what it did and what was inefficient in it |
| [`lustrum findings`](#findings) | What was inefficient in many sessions |
| [`lustrum report`](#reports) | Usage by day, project, branch, model, tool, skill, subagent or session |
| [`lustrum tool`](#one-tool) | What one tool was called with, how long that took, and its slowest calls |
| [`lustrum status`](#status) | What is wrong, and what the service is doing |
| [`lustrum reindex`](#reading-files-again) | Reads session files again |
| [`lustrum prices`](configuration.md#prices) | What each model costs, and newer prices |
| [`lustrum service`](#the-service) | Starts and stops the service |
| [`lustrum guide`, `lustrum skill`](agents.md) | For agents |

The examples on this page show a made-up history.

## One session

`lustrum session ID` shows one session. Without an ID it means the session that it runs in, so an agent in Claude Code can ask about itself. It reads what is new in the session first, so calls made moments ago are included, and warns if it couldn't do so in time.

```console
$ lustrum session
title: Move the tide tables to the new importer
session 5e550000-0000-4000-8000-000000000001, tidewater
2026-12-30 10:02 to 2026-12-30 11:25 (Europe/London)
cost $3.19, API-equivalent
tokens: 902 input, 24K output, 4.2M cache read, 34K cache write 5m, 233K cache write 1h, cache hit rate 94.0%
context size 131K, active 15m 17s, subagents 2m 37s combined
tool calls: 54, of which 4 failed and 1 denied
slowest, of 54 tool calls
   time  tool  descriptor   thread       at
 3m 18s  Bash  cargo build  main thread  12-30 10:03
  37.9s  Bash  cargo test   main thread  12-30 10:12
  33.9s  Bash  cargo test   main thread  12-30 10:13
  20.9s  Bash  cargo test   main thread  12-30 10:11
 18.4s*  Bash  cargo build  main thread  12-30 11:25
largest results, of 54 tool calls
   size  tool  descriptor                      thread                                      at
 120 KB  Bash  cargo tree                      main thread                                 12-30 10:06
  20 KB  Read  C:\dev\tidewater\src\import.rs  subagent general-purpose a0b1c2d3e4f5a6b7c  12-30 10:07
  ...
* may include waiting for permission or for earlier calls
by subagent
 thread                                      model               cost  tokens   active
 main thread                                 claude-opus-5-6    $3.03    4.2M  13m 47s
 subagent general-purpose a0b1c2d3e4f5a6b7c  claude-sonnet-5-6  $0.17    326K   2m 37s
findings:
- low-cache-hit, main thread, 12-30 11:18: 1 message read 0 of 102K context tokens from the cache, and began over 1 hour (the cache's lifetime) after the one before; at most $0.79 avoidable
- repeated-failure, main thread, 12-30 10:11 to 12-30 10:13: Bash `cargo test` failed 3 times in a row
- oversized-result, main thread, 12-30 10:06: a result of Bash was 120 KB
- slow-tool, main thread, 12-30 10:03: Bash `cargo build` took 3m 18s
rules:
...
```

- **The two lists of calls** have at most five each, without denied calls. The slowest ones leave out tools that wait for a person or a subagent.
- **By subagent** has the main thread first and then the most costly. Costs and tokens add up to the totals. Active time can be more than the total, because threads work at the same time. Without a subagent, this part is left out.
- **Findings** come from [fixed rules](numbers.md#findings), which the last lines describe.
- **If Claude Code recorded another cost,** a line says [how much more or less](numbers.md#compared-with-what-claude-code-records).

`--limit ROWS` changes how many threads and findings are shown, up to 100 findings. The main thread is one of the threads.

In WSL, give the session's ID: `lustrum.exe session "$CLAUDE_CODE_SESSION_ID"`. [Agents in WSL](agents.md#agents-in-wsl) says why.

## Findings

`lustrum findings` lists the findings of many sessions, those with the most to save first:

```console
$ lustrum findings --since 7d --project tidewater --limit 2
2026-12-25 to 2026-12-31 (Europe/London), API-equivalent cost
only: project tidewater (C:\dev\tidewater)
each finding is shown whole, with what is outside this period or filter
by rule
 rule              findings  sessions  at most avoidable
 repeated-failure         1         1                  -
 oversized-result         1         1                  -
 low-cache-hit            1         1              $0.79
 slow-tool                1         1                  -
session 5e550000-0000-4000-8000-000000000001, tidewater: Move the tide tables to the new importer
- low-cache-hit, main thread, 2026-12-30 11:18: 1 message read 0 of 102K context tokens from the cache, and began over 1 hour (the cache's lifetime) after the one before; at most $0.79 avoidable
- repeated-failure, main thread, 2026-12-30 10:11 to 2026-12-30 10:13: Bash `cargo test` failed 3 times in a row
(2 more findings, in these or other sessions; --limit shows more)
rules:
...
```

- **By rule** adds up all findings, listed or not. A session can have findings of several rules. If a price isn't known, another column says how many findings aren't in the cost.
- **Each session** is listed once, where its first finding ranks.
- **Each finding is shown whole,** so its cost can be more than what was spent in the period.

It takes [the options of `report`](#choosing-what-counts). `--session ID` shows the findings of one session instead, and can't be combined with those options. `--limit` shows more than 10, but 100 is the most.

## Reports

`lustrum report --by day|project|branch|model|tool|skill|subagent|session` adds up what was used, for each row and in total:

```console
$ lustrum report --by day --since 7d
2026-12-25 to 2026-12-31 (Europe/London), API-equivalent cost
by day
 day          cost  input  output  cache read  write 5m  write 1h  hit rate  sessions   active
 2026-12-28  $1.92  1.33K     35K        3.0M         0      186K     94.0%         3  13m 16s
 2026-12-29  $1.56  1.54K     37K        4.5M         0      184K     96.1%         2   18m 1s
 2026-12-30  $4.96  2.27K     59K        8.5M       34K      397K     95.1%         3  29m 52s
 total       $8.44  5.15K    131K       16.0M       34K      767K     95.2%         8    1h 1m
4 days without usage left out
```

Days without usage are left out, except with `--json`. If some tokens have no known price, a column `unpriced` and a line below say how many.

By tool, there is no cost, because one message can call several tools:

```console
$ lustrum report --by tool --since 7d --limit 3
2026-12-25 to 2026-12-31 (Europe/London)
by tool
 tool      calls  failed  failure rate  denied     p50     p95  exact calls  exact p50  exact p95      time  results  largest
 Bash         95       5          5.4%       2  3.47s*  39.4s*           55      3.44s      37.9s  16m 38s*   322 KB   120 KB
 WebFetch     42       1          2.4%       0  1.72s*  5.04s*           22      1.68s      4.01s   1m 32s*   105 KB   4.9 KB
 Grep         41       2          4.9%       0  0.28s*  0.80s*           24      0.19s      0.66s    15.9s*    97 KB   4.8 KB
 total       253      12          4.8%       2  1.13s*  18.6s*          145      1.06s      20.9s  18m 40s*   1.0 MB   120 KB
(3 more tools, counted in the total; --limit shows more)
* may include waiting for permission or for earlier calls
```

The three columns with "exact" are only about the calls whose start Claude Code recorded. [Tool time](numbers.md#tool-time) explains the difference.

By session, each row has the ID that `lustrum session` takes, and the highest cost comes first:

```console
$ lustrum report --by session --since 7d --limit 2
2026-12-25 to 2026-12-31 (Europe/London), API-equivalent cost
by session
 session                               started            cost  tokens  hit rate  subagents   active  project    title
 5e550000-0000-4000-8000-000000000001  2026-12-30 10:02  $3.19    4.5M     94.0%          1  15m 17s  tidewater  Move the tide tables to the new importer
 5e550000-0000-4000-8000-000000000046  2026-12-30 16:58  $1.11    3.9M     97.0%          0  10m 22s  tidewater  Replace the date parser
 total                                                   $8.44   16.9M     95.2%               1h 1m
(6 more sessions, counted in the total; --limit shows more)
```

These numbers are only of what the options choose, while `lustrum session` always shows the whole session. A title is cut after 100 characters. The active time of the rows needn't add up to the total. It can be more, because sessions can work at the same time. It can be less, because the total also has a session that worked without a message on these days, such as one with a command that ran past midnight. If it is more, a line says so. If it is less, a line only says so when all sessions are listed.

### Choosing what counts

`report`, `tool` and `findings` take these options:

| Option | Counts only |
|---|---|
| `--since DATE`, `--until DATE` | What happened on these local days, both included, from `30d` to `today` unless given |
| `--project NAME\|PATH` | This project. Every project of that name counts, and a note says so. A folder inside a project means that project, unless it is in another Git repository there. |
| `--branch BRANCH` | Work on this branch |
| `--worktree PATH` | Work in the worktree at this path, or around this folder |
| `--model MODEL` | Calls to this model |
| `--source NAME` | What was collected from this [source](configuration.md#sources) |

- **A date** is `today`, `7d`, `30d`, `all` or `YYYY-MM-DD`. `7d` and `30d` name the first of that many days, today included, so `--until 7d` ends six days ago.
- **More than once:** every option but the dates can be repeated, and any of its values then matches.
- **An empty value,** such as `--branch ""`, matches what has none. `--source` takes no empty one.
- **A path** can be relative to the current folder, so `--project .` works. One in WSL can also be written as Windows does, `\\wsl.localhost\Ubuntu\...`.
- **A source that you have removed** can still be named, which gives a warning, or exit code 4 if nothing that matches was collected from it.

## One tool

`lustrum tool NAME` shows how long the calls of one tool took, what it was called with, and its slowest calls. The name is the one that `lustrum report --by tool` prints, also for the tools of MCP servers:

```console
$ lustrum tool Bash --since 7d --limit 3
2026-12-25 to 2026-12-31 (Europe/London)
Bash: 95 calls, of which 5 failed and 2 denied
time 16m 38s*, p50 3.47s*, p95 39.4s*; of 55 exactly timed calls p50 3.44s, p95 37.9s
results 322 KB, largest 120 KB
by descriptor
 calls  failed  failure rate     p50      p95     time  descriptor
     9       1         11.1%  12.8s*  3m 18s*  5m 20s*  cargo build
     6       3         50.0%   20.9s    37.9s   2m 44s  cargo test
    50       0          0.0%  2.17s*   6.16s*   2m 9s*  (not known)
(6 more; --limit shows more)
slowest, of 93 calls
   time  session                               thread       at           descriptor
 3m 18s  5e550000-0000-4000-8000-000000000001  main thread  12-30 10:03  cargo build
  54.7s  5e550000-0000-4000-8000-000000000044  main thread  12-29 13:52  cargo build
 53.0s*  5e550000-0000-4000-8000-000000000044  main thread  12-29 14:01  npm run
(90 more; --limit shows more)
* may include waiting for permission or for earlier calls
```

- **By descriptor** has a row for each command, file, skill or the like, the one with the most time first. `(not known)` stands for the shell commands whose program isn't certain, and `-` for the calls without a descriptor. This table is left out with `--descriptor`, and for a tool that has no descriptors.
- **`--descriptor "cargo build"`** counts and lists only those calls. An empty one, `--descriptor ""`, means `(not known)` for a shell, and `-` for any other tool. The few calls of a shell that came without a command are `-` too, and can't be chosen.
- **`--calls failed|denied|largest`** lists the latest failed or denied calls, or those with the largest results, in place of the slowest.
- **`--limit ROWS`** changes the length of both lists, up to 100 each.
- **[The options of `report`](#choosing-what-counts)** choose the days, projects and so on.

If the tool has no calls, or no tool of that name is known, the answer says so, with exit code 0. Case matters: for `bash`, it points to `Bash`.

## Status

`lustrum status` shows what is wrong and what to do about it, then the sources and how far they are imported, prices, whether there is a [newer release](configuration.md#newer-releases), and the [folders](configuration.md#folders):

```console
$ lustrum status
lustrumd 0.2.0, protocol 8, database 2
no problems
sources
 name     state   followed by  progress                           path
 default  online  watching     up to date since 2026-12-31 14:01  C:\Users\me\.claude
prices: not updated automatically
update: none, last looked for 2026-12-31 14:02
configuration folder: C:\Users\me\.config\lustrum
data folder: C:\Users\me\.local\share\lustrum
state folder: C:\Users\me\.local\state\lustrum
default source folder: C:\Users\me\.claude
```

## Reading files again

`lustrum reindex` has the files that are still there read again from the start. What is stored from others is kept. You rarely need it. It returns as soon as the service has accepted it, and `status` shows when it has ended.

- `--source NAME` limits it to one source.
- `--since DATE` limits it to files with anything that may have happened since then.

## The service

`lustrum` runs the `lustrumd` beside it in the background, and most commands start it if it isn't running.

| Command | |
|---|---|
| `lustrum service start` | Starts the service, unless it runs already |
| `lustrum service stop` | Stops it, until you next use Lustrum or log in |
| `lustrum service restart` | Stops it, if it runs, and starts it again |
| `lustrum service enable` | Starts it whenever you log in, from where it is now, and saves [the folders](configuration.md#folders) of this shell |
| `lustrum service disable` | No longer starts it when you log in. One that runs goes on. |

`enable` needs no administrator. Run it again after you move the programs. What it adds depends on the system:

- **Windows:** an entry named `Lustrum` in the `Run` key of your part of the registry. If you have turned Lustrum off in Windows' settings, it stays off, and `enable` says so.
- **macOS:** a file in `~/Library/LaunchAgents`. `enable` can't see whether you have turned it off under System Settings > General > Login Items, so look there if it doesn't start.
- **Linux:** a systemd unit in `~/.config/systemd/user`. Without systemd, `lustrumd` can't start at login, and `enable` says so.

A copy with a `LUSTRUM_HOME` of its own can't be started at login, and neither can a development build.

## Output

**In a terminal** there are tables with colour, unless `NO_COLOR` is set. **Otherwise** it is compact text, with tabs between the columns. **With `--json`** it is one object.

- **Lists** show 10 rows and say how many they leave out. `--limit ROWS` changes that. By day, it keeps the latest. `status` lists at most 100 entries, but always every source.
- **Times** are local, or in UTC with a warning if the name of the system's time zone can't be told. The day on which a price starts is always in UTC.

### JSON

`status`, `reindex`, `session`, `findings`, `report`, `tool`, `prices`, `skill install` and `skill uninstall` take `--json`.

- **`schema_version`** is 2. It only changes if a script could break.
- **Amounts** are exact, with the unit in the name, such as `cost_usd` and `active_ms`. Times are in UTC.
- **A list** with a `total` has its `items` and `is_complete`, which is `false` if not all of them are in `items`. `slowest_tool_calls` and `largest_tool_calls` have no `total`, and at most 5 calls each.
- **A finding** also has what is `involved` in it: up to 20 calls, messages or compactions.
- **`descriptor`** is the short description of a tool call, such as `cargo build` or a file. It is `null` with `is_descriptor_known` `false` for a shell command whose program isn't certain. `null` with `true` only means that no descriptor was kept.
- **`tool`** has the whole tool's `descriptors` even with `--descriptor`, which is then in `only`. `listed` says which calls are in `calls`, and `other_case` names the tool that is spelled the same but for its case.

## Exit codes

| | |
|---|---|
| 0 | Success, also if nothing matched |
| 1 | An unexpected failure |
| 2 | Invalid arguments |
| 3 | The service couldn't be started or reached |
| 4 | Something that you named wasn't found, such as a source, a project or a session |

The error says what to do. A [sandbox](agents.md#agents-in-a-sandbox) that an agent runs in can cause exit code 3.
