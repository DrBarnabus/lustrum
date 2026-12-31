# Lustrum

Simple, fast, local agent analytics for Claude Code: where did the time, tokens and money go?

> **Status:** early development. Lustrum can be [installed](#installing), and shows its numbers in a [desktop app](#the-desktop-app) and on the [command line](#reports).

Lustrum reads the session files Claude Code already writes and turns them into numbers you can explore.

- **`lustrum`**: a command line tool, so agents can check their own usage.
- **`lustrum-app`**: a native desktop app built with [GPUI](https://gpui.rs).
- **`lustrumd`**: a background service that collects the data and answers both.

Today `lustrumd` imports your sessions into a local database, and keeps up with new ones for as long as it runs. It also answers questions about them, about the ones that are running right now, and about how it is doing, from other programs of the same user, over a named pipe on Windows and a Unix socket elsewhere. `lustrum` can [show what a session did](#sessions), [list what was inefficient](#sessions), [report on your usage](#reports), [say what `lustrumd` is doing](#checking-on-lustrum) and [control it](#controlling-the-service). `lustrum-app` [shows the same numbers in a window](#the-desktop-app), to click through from a total to the calls behind it.

## Principles

- **Numbers only.** No AI analysis, and it never spends your tokens.
- **Private.** Your data stays on your machine, and there is no telemetry. After it starts and then once a day, Lustrum asks GitHub whether there is [a newer release](#newer-releases), which you can turn off. It downloads [newer prices](#newer-prices) only if you ask for them. Lustrum keeps numbers, plus session titles, file paths, branch names and short tool descriptions, such as `cargo build` or the site a page was fetched from. It never keeps prompts, replies or file contents.
- **Fast.** Quick to open, quick to filter, and it keeps up with running sessions.
- **Small.** It does a few things well.

Windows, macOS and Linux are all supported targets.

Lustrum is an independent project, and isn't affiliated with Anthropic, who make Claude Code.

## Installing

There are two ways: a release, or the source. **Until 0.2.0 is released, only the source works.**

### A release

| | Windows (PowerShell) | macOS, Linux, and Windows (Git Bash or MSYS2) |
|---|---|---|
| Install or upgrade | `irm https://github.com/DrBarnabus/lustrum/releases/latest/download/install.ps1 \| iex` | `curl -fsSL https://github.com/DrBarnabus/lustrum/releases/latest/download/install.sh \| bash` |
| Uninstall | `irm https://github.com/DrBarnabus/lustrum/releases/latest/download/uninstall.ps1 \| iex` | `curl -fsSL https://github.com/DrBarnabus/lustrum/releases/latest/download/uninstall.sh \| bash` |

Releases are for Windows on x64, Linux on x86_64 with glibc 2.28 or later, and macOS 15 or later on Apple silicon. On another system the script says so before it downloads anything. It compares the download with the checksums of the release before it changes anything.

To get a certain release, end the command with `| bash -s -- --version 0.2.0`, or in PowerShell use `& ([scriptblock]::Create((irm ADDRESS))) -Version 0.2.0` with the same address. `--from PLACE`, or `-From PLACE`, takes the files of a release from a folder, or releases from another address than GitHub's.

### The source

```sh
git clone https://github.com/DrBarnabus/lustrum.git
cd lustrum
```

You also need [Rust](https://rustup.rs) and the tools for C and C++ of your system. The scripts check for both, and say what is missing. The first build takes several minutes, because it compiles DuckDB and the app. Lustrum itself needs no administrator, but installing those tools can.

| | Windows (PowerShell) | macOS, Linux, and Windows (Git Bash or MSYS2) |
|---|---|---|
| Install or upgrade | `powershell -ExecutionPolicy Bypass -File scripts\install.ps1 -FromSource` | `scripts/install.sh --from-source` |
| Uninstall | `powershell -ExecutionPolicy Bypass -File scripts\uninstall.ps1` | `scripts/uninstall.sh` |

`just install` runs `scripts/install.sh --from-source`, on Windows too. To upgrade, run `git pull` first.

The version comes from Git: `lustrum --version` says `0.1.1-preview.9+b5bcc5f` for the ninth commit after 0.1.0, which leads to 0.1.1. That needs the whole history and its tags, so a clone made with `--depth` only builds after `git fetch --unshallow --tags`. A source archive has no history and builds as 0.0.0, unless you set `LUSTRUM_VERSION` to its version. Uncommitted changes are pointed out, because the version says nothing about them.

### Libraries on Linux

The app needs some libraries. On Debian and Ubuntu they are in these packages, the first line for running it, the second for building it, and the third for a graphics driver, which most desktops have:

```sh
sudo apt install libfontconfig1 libxcb1 libxkbcommon0 libxkbcommon-x11-0
sudo apt install pkg-config libfontconfig-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev
sudo apt install libvulkan1 mesa-vulkan-drivers
```

Without the libraries, as on a server, the script installs only `lustrum` and `lustrumd`, and says what the app needs. Install that and run the script again to add the app. Once the app is installed, an upgrade needs them too.

### What the scripts do

- **Installing** puts `lustrum`, `lustrumd` and `lustrum-app` into `~/.local/bin`, and the licence notices into `~/.local/share/doc/lustrum`. It adds the app to your applications under the name Lustrum: a shortcut in the Start menu on Windows, `Lustrum.app` in `~/Applications` on macOS, and on Linux an entry in `~/.local/share/applications` with icons in `~/.local/share/icons/hicolor`. If something else is there under that name, it stays, and the script says so. The app doesn't open by itself. The script starts the service, now and whenever you log in. A first installation in a terminal then asks, for each [source](#sources-and-prices), whether to install [the agent skill](#the-skill) there, and the answer is no unless you say yes. Without a terminal it isn't installed, and the script says how to do that.
- **PATH** is yours to change. If `~/.local/bin` isn't on it, the script ends by saying what to add and where. For zsh and Bash that is the line `export PATH="$HOME/.local/bin:$PATH"` in the start file that it names, for fish it is `fish_add_path ~/.local/bin`, and on Windows you add the folder to `Path` under "Edit environment variables for your account".
- **Upgrading** is running the same command again. A version older than the installed one is refused. If you have turned off the start at login, it stays off, and the [folders](#folders) stay the same. If the build or the download fails, the installed version stays as it is and keeps running. An open window of the app stays open too, with the version from before, until you close it and open it again. After `install.ps1`, that version stays in a folder beside the programs until a later upgrade. The script asks nothing about the skill, but updates it where it is installed, and leaves a copy that you have edited.
- **Uninstalling** removes the skill from every source, unless you have edited it or the source can't be reached, and then the programs, the app's entry, the notices and the start at login. An entry of that name that isn't Lustrum's stays. It leaves your PATH alone, so take the folder off it yourself if no other program needs it. It asks before it deletes the configuration, the database, the logs, and the filter and the place of the window that the app remembers. Without a terminal it keeps them, unless you pass `--delete-data`, or `-DeleteData` in PowerShell, in the same way as `--version` above.

If the service fails after an upgrade, look at the latest [log](#folders) first:

- **It doesn't say why the service stopped:** it may still be updating the database. Wait for some minutes, and run `lustrum service start`.
- **It says that this version only supports an older schema version:** the database is fine, but comes from a newer Lustrum. Install that one again.
- **It says that the database is damaged or could not be migrated:** to start again, run `lustrum service stop`, delete `lustrum.db`, `lustrum.db-wal`, `lustrum.db-shm` and `lustrum.db-journal` in the data folder, as far as they exist, and run `lustrum service start`. It then imports your sessions again. Claude Code deletes old sessions, so those that are gone from its folder by then are lost for good.

## The desktop app

Start Lustrum from the Start menu, from `~/Applications` on macOS, or from the applications of your Linux desktop. `lustrum-app` in a terminal opens the same window. It starts the service if it isn't running, and what it shows keeps up with your sessions. Light or dark follows your system. The window opens where you left it, with the same size, and maximised if it was. If its screen is gone, it opens in the middle of the main one. macOS doesn't tell whether a window is zoomed, so that one only keeps its size, and under Wayland the system chooses the place.

| Page | |
|---|---|
| Overview | Cost, tokens, active time, sessions and cache hit rate against the period before, the cost over time, breakdowns by project, model and subagent type, when you work, how many sessions ran at once, and which run now. A click on a headline number or a part of a chart opens the sessions behind it, and one on a row of a breakdown narrows the filter to that row. "Show all" beside the running sessions leads to Live. |
| Live | A card for each running session, those that wait for you first, with what it is doing, its model, the size of its context and its cost so far. Beside them is what the chosen one does as it happens: turns, tool calls, subagents and compactions. A click on one of those leads to its place in the session's timeline. |
| Sessions | Every session that the filter lets through, sorted by any column, with the most costly first |
| Tools | Every tool with its calls, failure rate, times and result sizes, sorted by any column. The chosen one has its calls or its p95 time per day, the commands, files, skills, subagent types or hosts that it was called with, and its slowest, failed and denied calls and those with the largest results. A click on a day narrows the filter to that day, and one on a call opens it in its session. |
| Efficiency | The cache hit rate and the share of tool calls that failed over time, each compaction at the size of its context, and the [findings](#sessions) of all sessions, by rule, with the most that could have been saved. A click on the cache hit rate of a day opens its sessions, the lowest rate first. A day of failures opens Tools for that day, with the highest failure rate first. A click on a compaction or a finding opens its place in the session. |
| A session | Opens from the list of sessions, a running session, a call, a finding or a compaction. It has the totals, a timeline of its threads with every turn, tool call and compaction and the size of the context, and below it the tools, the subagents and the [findings](#sessions). A click on a tool opens it on the page of tools. It also leads to the session's file, as long as Claude Code keeps it. |

- **The filter** at the top applies to every page: dates, projects, models, branches, worktrees, and sources if there is more than one. Live only uses projects and sources. What is set shows as chips that you can remove, and it is there again at the next start. A session's page always shows the whole session.
- **The timeline** zooms with `Ctrl` and the wheel, and moves sideways with `Shift` and the wheel. `Ctrl+0` shows the whole session again. A click on a call shows its numbers, and a click on a finding leads to the calls involved.
- **Back and Forward** lead through what you have opened and clicked, each time with its filter, like in a browser. They are at the top of the window, on `Alt+Left` and `Alt+Right`, or `Cmd+[` and `Cmd+]` on macOS, and on the side buttons of a mouse.
- **Keys:** `Ctrl+K` goes to any page, project or session by name, `Ctrl+F` to the filter, and `Esc` back from a session. Hover over a control to see its key. On macOS it is `Cmd` instead of `Ctrl`.

At the bottom left, the app says whether the service is up to date, importing, in trouble or out of reach, or that there is a [newer release](#newer-releases). A click there names each problem and what to do about it, and the newer release, with the command that installs it and a link to what is new. Below that are the version of the app and "Report a problem", which opens the form for it on GitHub in your browser. Opening it tells GitHub only the version, and your operating system and processor. Nothing is published until you send the form.

## Sources and prices

`lustrumd` reads `~/.claude`, or `CLAUDE_CONFIG_DIR` if that is set, and never writes to it. The only thing that Lustrum ever writes there is [the skill](#the-skill), and only when you ask for it, or bring it up to date or remove it when you upgrade or uninstall. To collect from somewhere else, or to change what a model costs, put a `config.toml` in the configuration folder. `lustrumd` takes up changes to it within a few seconds, without a restart. If it can't understand the file, it doesn't start, or goes on with what the file said before if it is already running, and logs what is wrong. If the file is deleted or emptied, or names no source any more, `lustrumd` goes back to the default folder after a minute.

```toml
[[source]]
name = "windows"
path = "~/.claude"

[[source]]
name = "wsl"
path = '\\wsl.localhost\Ubuntu\home\me\.claude'

[updates]
check = true         # see "Newer releases" below

[prices]
auto_update = false  # see "Newer prices" below

[prices.models."claude-example"]
input = 5.0          # dollars per million tokens
output = 25.0
cache_read = 0.5     # calls that need a rate you leave out get no cost
cache_write_5m = 6.25
cache_write_1h = 10.0
web_search = 0.01    # dollars per search
from = 2026-12-01    # optional; without it, applies to all dates
```

Lustrum has the system tell it about changes in a source, and looks for them itself every 2 seconds where the system can't, as in WSL and on network drives. If it chooses wrongly for a source, `mode = "watch"` or `mode = "poll"` in its entry decides it.

A price here replaces everything that Lustrum knows about the price of that model from then on: calls in fast mode or limited to one region get no cost, and calls with a long context cost the normal rates.

What was collected from a source stays when you remove it, or point it at another folder. A source with another name is another source, even if it has the same folder, and what was collected before keeps the old name. As long as `config.toml` names no source, the only one is called `default`. To carry on with it when you add others, give it that name instead of `windows`.

### Seeing the prices

`lustrum prices list` shows the price of each model now, and the prices that are known to start later: the rates for input, output and the cache in dollars per million tokens, the day in UTC on which each starts, and whether it is bundled, downloaded or your own. A rate that isn't known is shown as `unknown`. With `--json` it also gives the price of a web search, the rates for long contexts and the multipliers for speed and region. A model's first price also covers calls made before that day, so a price in use can have a day that is still to come. A `*` marks a model that costs more with a long context. Of the prices in use, your own come first, and then the newest. Those that start later are listed soonest first.

### Newer prices

Lustrum comes with the prices of Claude models, each checked by a person. It can also download newer ones, which nobody has checked. That is off unless you turn it on:

```toml
[prices]
auto_update = true
```

`lustrumd` then downloads [LiteLLM's public price list](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json) from `raw.githubusercontent.com` at once, and again every 24 hours. If that fails, it tries again after an hour. The request says nothing about you or your computer, but GitHub sees the address it comes from, as with any download. It goes through the proxy in `ALL_PROXY`, `HTTPS_PROXY` or `HTTP_PROXY`, or the one in Windows' settings.

Only the prices of Claude models are kept. A new price applies from the day it was first downloaded, so earlier costs stay as they are, unless their model had no price at all. A price that can't be right, such as one that is ten times higher than before, is left out and named in the log. Your own prices in `config.toml` come first.

If you turn it off again, nothing more is downloaded, but the prices that were stay in use. `lustrumd` also downloads nothing by itself as long as it can't understand `config.toml`, or in the minute after the file stopped naming a source. To look for newer prices once, whether or not this is on, run `lustrum prices update`.

`prices update` says that it uses the network before it does. It waits for the download, then says which models have new prices and which kept theirs because the listed one can't be right. If it fails, it says why, and the prices from before stay in use. If a download is already under way, it waits for that one.

### Newer releases

`lustrumd` looks for a newer release of Lustrum a minute after it starts, and then every 24 hours. If that fails, it tries again after an hour. `lustrum status` and [the app](#the-desktop-app) say when there is one, with the command that installs it. Lustrum never upgrades itself.

It asks `https://api.github.com/repos/DrBarnabus/lustrum/releases/latest`, or where GitHub redirects that to, and reads only the version in the answer. The request names the program, `lustrum`, and says nothing else about you or your computer, not even which version you have. GitHub sees the address it comes from, as with any request. It goes through the same proxy as [newer prices](#newer-prices). To turn it off, put this in `config.toml`:

```toml
[updates]
check = false
```

That also works while `lustrumd` runs, and `status` and the app then say nothing about releases any more. As long as `lustrumd` can't understand `config.toml`, or in the minute after the file stopped naming a source, it doesn't ask either. A development build, a copy with `LUSTRUM_HOME` and a build without a version never ask.

## Checking on Lustrum

| Command | |
|---|---|
| `lustrum status` | Shows what is wrong, then the sources and how far they are imported, prices, whether there is a newer release, and folders |
| `lustrum reindex` | Has the files that are still there read again from the start. What is stored from others is kept. |

`reindex` returns as soon as the service has accepted it, and `status` shows when it has ended. `--source NAME` limits it to one source, and `--since DATE` to files with anything that may have happened since then, where the date is `today`, `7d` or `30d` for that many local days including today, `all`, or `YYYY-MM-DD`. Without it, every file is read.

## Sessions

`lustrum session ID` shows what one session cost, what it did and what was inefficient in it. Without an ID it means the session that it runs in, so an agent in Claude Code can ask about itself. It reads what is new in the session first, so calls made moments ago are included, and warns if it couldn't do so in time.

```console
$ lustrum session
title: Prune the orchard
session 5e550000-0000-4000-8000-000000000001, orchard
2026-12-28 10:00 to 2026-12-28 11:14 (Europe/London)
cost $2.31, API-equivalent
tokens: 41K input, 30K output, 2.8M cache read, 20K cache write 5m, 190K cache write 1h, cache hit rate 91.8%
context size 88K, active 24m 10s, subagents 3m 30s combined
tool calls: 57, of which 4 failed and 1 denied
slowest, of 57 tool calls
   time  tool  descriptor   thread       at
 3m 18s  Bash  cargo build  main thread  12-28 10:02
   ...
largest results, of 57 tool calls
   size  tool  descriptor  thread       at
 120 KB  Bash  cargo tree  main thread  12-28 10:41
   ...
by subagent
 thread                                      model            cost  tokens  active
 main thread                                 claude-alder-9  $2.02    2.6M  21m 5s
 subagent general-purpose a0b1c2d3e4f5a6b7c  claude-larch-9  $0.29    470K  3m 30s
findings:
- low-cache-hit, main thread, 12-28 10:13: 1 message read 0 of 110K context tokens from the cache, and began over 5 minutes (the cache's lifetime) after the one before; at most $0.38 avoidable
- oversized-result, main thread, 12-28 10:41: a result of Bash was 120 KB
- slow-tool, main thread, 12-28 10:02: Bash `cargo build` took 3m 18s
rules:
oversized-result: A tool returned a very large result. Images that were read don't count.
low-cache-hit: Messages with a large context read little of it from the cache.
slow-tool: A tool call ran for a long time.
```

- **The two lists of calls** have at most five each. Neither counts denied calls. The slowest ones leave out tools that wait for a person or a subagent, and a time is marked with `*` if it may include waiting for permission or for earlier calls.
- **By subagent** has the main thread first and then the most costly. Its costs and tokens add up to the totals, but active time can be more than the total, because threads work at the same time. It is left out if there is no subagent.
- **Findings** come from fixed rules: calls of one tool with the same descriptor failing several times, a very large result other than an image that was read, a file read several times with results of the same size, a low cache hit rate, repeated compaction and a slow tool call. Only a low cache hit rate has a cost, which is the most that could have been saved. It also says how many of the messages began after the lifetime of the cache, 5 minutes or an hour, counted from the beginning of the message before. The service gives at most 100 findings of a session.

`--limit ROWS` changes how many subagents and findings are shown, and `--json` also lists up to 20 of the calls, messages or compactions involved in each finding. There, a shell command whose program isn't certain has `null` as its `descriptor` and `false` as `is_descriptor_known`. `null` with `true` means only that no descriptor was kept. Inside WSL the session's ID isn't handed to `lustrum.exe`, so give it: `lustrum.exe session "$CLAUDE_CODE_SESSION_ID"`.

`lustrum findings` lists the findings of many sessions, those with the most to save first:

```console
$ lustrum findings --since 7d --project orchard
2026-12-22 to 2026-12-28 (Europe/London), API-equivalent cost
only: project orchard (/home/me/orchard)
each finding is shown whole, with what is outside this period or filter
by rule
 rule              findings  sessions  at most avoidable
 oversized-result         1         1                  -
 low-cache-hit            1         1              $0.38
 slow-tool                1         1                  -
session 5e550000-0000-4000-8000-000000000001, orchard: Prune the orchard
- low-cache-hit, main thread, 2026-12-28 10:13: 1 message read 0 of 110K context tokens from the cache, and began over 5 minutes (the cache's lifetime) after the one before; at most $0.38 avoidable
- oversized-result, main thread, 2026-12-28 10:41: a result of Bash was 120 KB
- slow-tool, main thread, 2026-12-28 10:02: Bash `cargo build` took 3m 18s
rules:
oversized-result: A tool returned a very large result. Images that were read don't count.
low-cache-hit: Messages with a large context read little of it from the cache.
slow-tool: A tool call ran for a long time.
```

**By rule** adds up all findings, listed or not: how many there are, in how many sessions, and what could have been saved at most. A session can have findings of several rules. If a price isn't known, another column says how many findings aren't in that cost.

It takes the same [options](#reports) as `report`, and each session is listed once, with its project and title, where its first finding ranks. A finding counts for a period if it overlaps it, and under the other options only if something involved in it passes them. Each finding is shown whole, with what is outside the period or filter, so its cost can be more than everything that was spent in them. `--session ID` shows the findings of one session instead, and can't be combined with those options. `--limit` shows more than 10 findings, but 100 is the most, as it is for the findings of `lustrum session` and the lists of `lustrum status`.

## Reports

`lustrum report --by day|project|branch|model|tool|skill|subagent|session` adds up what was used, for each row and in total:

```console
$ lustrum report --by model --since 7d
2026-12-22 to 2026-12-28 (Europe/London), API-equivalent cost
by model
 model             cost  input  output  cache read  write 5m  write 1h  hit rate  sessions   active
 claude-alder-9  $12.40    41K    310K       18.6M      190K      910K     94.2%        14    3h 5m
 claude-larch-9   $0.85   9.8K     22K        1.4M      210K         0     86.4%         6  41m 12s
 total           $13.25    51K    332K       20.0M      400K      910K     93.6%        15   3h 31m
a session and its time can count in several rows, so these can add up to more than the total
```

By session, each row has the ID that `lustrum session` takes, and the highest cost comes first:

```console
$ lustrum report --by session --since 7d --limit 2
2026-12-22 to 2026-12-28 (Europe/London), API-equivalent cost
by session
 session                               started             cost  tokens  hit rate  subagents   active  project  title
 5e550000-0000-4000-8000-000000000002  2026-12-23 14:20   $3.47    5.9M     95.1%          4   48m 2s  orchard  Count the pears
 5e550000-0000-4000-8000-000000000001  2026-12-28 10:00   $2.31    3.1M     91.8%          1  24m 10s  orchard  Prune the orchard
 total                                                   $13.25   21.7M     93.6%              3h 31m
(13 more sessions, counted in the total; --limit shows more)
```

These numbers are only of what the options choose, while `lustrum session` always shows the whole session. A title is cut after 100 characters. The total can have more active time than the sessions listed: that of one without a message on these days, such as one from the day before with a command that ran past midnight. A line says so.

Cost is what the same calls would cost through the API, which isn't what a subscription charges. Tokens without a known price are shown apart. By tool, there is no cost, because one message can call several tools. It shows calls, failures, denied calls, times and result sizes, and marks a time with `*` if it may include waiting for permission or for earlier calls. Beside those are the number of exactly timed calls, and the p50 and p95 of those calls alone, whose times include no waiting for permission or for earlier calls. A tool that asks you something still waits for your answer. [How the numbers are worked out](docs/numbers.md) has the rules behind them, and what they leave out.

| Option | Counts only |
|---|---|
| `--since DATE`, `--until DATE` | What happened on these local days, both included: `today`, `7d`, `30d`, `all` or `YYYY-MM-DD`. From `30d` to `today` unless given. `7d` and `30d` name the first of that many days, so `--until 7d` ends six days ago. |
| `--project NAME\|PATH` | This project. Every project of that name counts, and a note says so. A folder that exists and is inside a project means that project, unless it is in another Git repository there. |
| `--branch BRANCH` | Work on this branch |
| `--worktree PATH` | Work in the worktree at this path, or around this folder |
| `--model MODEL` | Calls to this model |
| `--source NAME` | What was collected from this source. A name that isn't configured, such as that of a source that you removed, gives a warning, or exit code 4 if nothing that matches was collected under it in the period. |

An option other than the dates can be given more than once, and any of its values then matches. An empty value, such as `--branch ""`, matches what has none, except for `--source`, where it is refused. A path can be relative to the current folder. One inside WSL can be written as Windows does, `\\wsl.localhost\Ubuntu\...`, so `.` works there with `lustrum.exe`. By day, days without usage are left out, and a line says how many, while `--json` keeps them. `--limit` keeps the latest of the days that are shown. `--json` gives exact amounts, such as `cost_usd` and `active_ms`.

### One tool

`lustrum tool NAME` shows how long the calls of one tool took, what it was called with and its slowest calls. The name is the one that `lustrum report --by tool` prints, also for the tools of MCP servers:

```console
$ lustrum tool Bash --since 7d --limit 3
2026-12-22 to 2026-12-28 (Europe/London)
Bash: 1,204 calls, of which 61 failed and 3 denied
time 3h 12m*, p50 0.41s*, p95 41.2s*; of 212 exactly timed calls p50 0.22s, p95 18.4s
results 3.1 MB, largest 120 KB
by descriptor
 calls  failed  failure rate     p50      p95     time  descriptor
    84      12         14.3%  38.1s*  2m 41s*   1h 2m*  cargo build
    91       7          7.7%  1.20s*   33.0s*  19m 5s*  (not known)
   310       0          0.0%  0.09s*   0.31s*   41.0s*  git status
(118 more; --limit shows up to 100)
slowest, of 1,201 calls
   time  session                               thread       at           descriptor
 3m 18s  5e550000-0000-4000-8000-000000000001  main thread  12-28 10:02  cargo build
   ...
* may include waiting for permission or for earlier calls
```

- **By descriptor** has a row for each command, file, skill or the like, the one with the most time first. `(not known)` stands for the shell commands whose program isn't certain, and `-` for the calls without a descriptor. The table is left out with `--descriptor`, and for a tool that has no descriptors.
- **`--descriptor "cargo build"`** counts and lists only those calls. An empty one, `--descriptor ""`, means `(not known)` for a shell, and `-` for any other tool. The few calls of a shell that came without a command are `-` too, and can't be chosen.
- **`--calls failed|denied|largest`** lists the latest failed or denied calls, or those with the largest results, in place of the slowest.
- **`--limit ROWS`** changes the length of both lists, up to 100 each.
- **`--json`** has the whole tool's `descriptors` even with `--descriptor`, which is then in `only`. `listed` says which calls are in `calls`.

It takes the same options as `report`. A tool without calls gives an empty answer. If no tool of that name is known, the answer names the one that is spelled the same but for its case, as `other_case` in JSON.

## Output and exit codes

`status`, `reindex`, `session`, `findings`, `report`, `tool`, `prices`, `skill install` and `skill uninstall` start the service if it isn't running. In a terminal they print tables with colour, unless `NO_COLOR` is set, and otherwise compact text whose columns are separated by tabs. With `--json` they print one object with a `schema_version`, and times in UTC. A list with a `total` has its `items` and `is_complete`, which is `false` if not all of them are in `items`. `slowest_tool_calls` and `largest_tool_calls` have no `total`, and at most 5 calls each. Other times and all dates are local, apart from the day on which a price starts, or in UTC with a warning if the name of the system's time zone can't be told.

Lists show 10 rows and say how many they leave out, which `--limit ROWS` changes. `status` gets at most 100 entries of a list from the service, but its list of sources is always complete.

The exit code is 0 for success, 1 for an unexpected failure, 2 for invalid arguments, 3 if the service couldn't be started or reached, and 4 if something that you named wasn't found, such as a source, a project or a session. A sandbox that an agent runs in can keep `lustrum` from reaching the service, so exclude it from the sandbox.

## For agents

`lustrum guide` prints a short guide for coding agents: when to use Lustrum, its commands, what the numbers mean, the keys of `config.toml`, and how to use it from WSL or a sandbox. It needs no service. At every start, `lustrumd` also writes it to `AGENTS.md` in the [configuration folder](#folders), so it matches the installed version. That file is Lustrum's, and changes to it are lost. An `AGENTS.md` there that Lustrum didn't write is left as it is, also when you [uninstall](#installing) and delete the data.

### The skill

A skill is a short file that an agent finds by itself. Lustrum's tells it to use `lustrum` when you ask about the cost, tokens, time or efficiency of sessions, and never unprompted, because that would spend your tokens. It gives the agent no permissions. Nothing installs it unless you ask, with these commands or at the question of the [install script](#installing):

| Command | |
|---|---|
| `lustrum skill print` | Prints the skill, so that you can read it first |
| `lustrum skill install` | Installs it for every [source](#sources-and-prices), or updates it |
| `lustrum skill uninstall` | Removes it from every source |

`--source NAME` limits `install` and `uninstall` to one source, and `skill print` needs no service. The skill is the file `skills/lustrum/SKILL.md` in the source's folder, such as `~/.claude/skills/lustrum/SKILL.md`. Nothing else in that folder is touched, apart from creating `skills` if there is none. The [install and uninstall scripts](#installing) update it and remove it. If you replace the programs in another way, run `lustrum skill install` again to update it. Run `lustrum skill uninstall --source NAME` before you take a source out of `config.toml`, because Lustrum only knows the ones that are in it.

```console
$ lustrum skill install
windows: installed, C:\Users\me\.claude\skills\lustrum\SKILL.md
wsl: installed, \\wsl.localhost\Ubuntu\home\me\.claude\skills\lustrum\SKILL.md
```

A `SKILL.md` there that Lustrum didn't write, or that you have edited since, is never replaced or removed, and neither is one that is read-only or a link. Lustrum knows its own file by a checksum in the last line. The command then says what is in the way, does the other sources, and ends with exit code 1. The same goes for a source that can't be reached.

The skill is one file for every system, so you can share it between them, for example in a dotfiles repository. It tells an agent inside WSL to call `lustrum.exe`, the Windows program, and `lustrum` only if that isn't found. Claude Code asks before it runs `lustrum.exe session "$CLAUDE_CODE_SESSION_ID"`, even if `Bash(lustrum.exe *)` is allowed, because of the variable in it, and a rule with exactly this command allows it: `Bash(lustrum.exe session "$CLAUDE_CODE_SESSION_ID")`. To install it for agents there, add the distribution's folder as a source to `config.toml`, and install the skill for it, on Windows:

```toml
[[source]]
name = "wsl"
path = '\\wsl.localhost\Ubuntu\home\me\.claude'
```

```sh
lustrum skill install --source wsl
```

If `skills`, `skills/lustrum` or `SKILL.md` there is a link that was made inside WSL, as with a dotfiles repository, Windows programs can't follow it, so `install` and `uninstall` change nothing there and say so. Either install the skill on Windows, commit it, and pull it in WSL, or run the command that `install` shows, inside WSL. It is this one, with the source's own path:

```sh
skill=$(lustrum.exe skill print) && mkdir -p ~/.claude/skills/lustrum && printf '%s\n' "$skill" > ~/.claude/skills/lustrum/SKILL.md
```

It writes over whatever `SKILL.md` is there. An upgrade can't update a skill behind such a link, so do the same again after one.

`~/.local/bin` of Windows has to be on the [Windows PATH](#installing), or WSL doesn't find `lustrum.exe`. As soon as `config.toml` names a source, it has to name all of them, so [list the Windows folder too](#sources-and-prices).

## Controlling the service

`lustrum` runs the `lustrumd` beside it in the background.

| Command | |
|---|---|
| `lustrum service start` | Starts the service, unless it runs already |
| `lustrum service stop` | Stops it |
| `lustrum service restart` | Stops it, if it runs, and starts it again |
| `lustrum service enable` | Starts it whenever you log in, from where it is now, and saves the folders of this shell |
| `lustrum service disable` | No longer starts it when you log in. One that runs goes on. |

`enable` adds an entry named `Lustrum` to the `Run` key of your part of the Windows registry, a file to `~/Library/LaunchAgents` on macOS, or a systemd unit to `~/.config/systemd/user` on Linux. None of them needs an administrator. Run it again after you move the programs. A Linux system without systemd can't start `lustrumd` at login, and `enable` says so. If you have turned Lustrum off in Windows' settings, it stays off, and `enable` says so. On macOS, `enable` can't see whether you have turned it off under System Settings > General > Login Items, so look there if it doesn't start.

A copy with a `LUSTRUM_HOME` of its own can't be started at login, and neither can a development build.

## Folders

They are the same on Windows, macOS and Linux:

| | With `LUSTRUM_HOME` | Without it |
|---|---|---|
| Configuration | `$LUSTRUM_HOME` | `$XDG_CONFIG_HOME/lustrum`, or `~/.config/lustrum` |
| Database and logs | `$LUSTRUM_HOME/data` | `$XDG_DATA_HOME/lustrum`, or `~/.local/share/lustrum` |
| State | `$LUSTRUM_HOME/state` | `~/.local/state/lustrum` |

The state folder also has what the app remembers: the filter in `app-filter.json`, and the place and size of its window in `app-window.json`.

The first start saves which configuration, data and Claude Code folders it uses in `folders.toml` in the state folder. Every later start uses the same ones, even if `XDG_CONFIG_HOME`, `XDG_DATA_HOME` or `CLAUDE_CONFIG_DIR` has changed. To use the folders that these variables name now, run `lustrum service enable`, which also restarts a service that runs with others. It doesn't move the database. If a later start finds no database in the saved data folder, it warns and creates a new one. Another `LUSTRUM_HOME` is a separate copy with folders of its own. On macOS and Linux its path can have at most 80 bytes, because a socket is created in the state folder. There, `lustrumd` also refuses to start as root if the home it would use belongs to another user, so don't run it with `sudo`.

`lustrumd` logs to standard error and to the `logs` folder beside the database. It starts a new file each day in UTC, and keeps the last 7. A start that fails before it knows the data folder is logged in the `logs` folder in the state folder instead. The log never names a file unless `LUSTRUM_LOG` is set to `debug`.

The app logs in the same way, in files named `lustrum-app` and the day in the `logs` folder in the state folder. If it falls over, the last lines say where in its code, and also why if it couldn't start. Unless `LUSTRUM_LOG` is set to `debug`, nothing of your sessions is in them: no title, path or prompt.

## Developing

`just dev` builds a development copy and runs its service until you press Ctrl+C. It keeps everything in `target/dev-home`, so it can run beside an installed copy. To control it from another terminal, set `LUSTRUM_HOME` to that folder, and use `target/debug/lustrum`. A development build doesn't start without that variable. To see the app with the same data, set it as well and run `cargo run --package lustrum-app`.

The icon files for Windows and macOS are made from the drawings of the logo in `crates/lustrum-app/icons/logo`. `just icons` makes them again after a change.

`just notices` writes `target/THIRD-PARTY-NOTICES`, the licences of everything that is linked into the programs, which each release carries. It needs [cargo-about](https://github.com/EmbarkStudios/cargo-about). What that can't find is collected in `tools/notices`. If an update of a dependency leaves a licence unclear, `just notices` or a test says so, and `tools/notices/notices.toml` is the file to change.

`just check` runs every check, and `just` lists the other commands.

[CONTRIBUTING.md](CONTRIBUTING.md) says how to send a change, and [SECURITY.md](SECURITY.md) how to report a security problem privately.

## Licence

Licensed under either the [Apache License, Version 2.0](LICENSE-APACHE) or the [MIT licence](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 licence, shall be dual licensed as above, without any additional terms or conditions.
