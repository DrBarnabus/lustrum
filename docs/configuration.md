# Configuration

Lustrum needs no configuration. It collects from `~/.claude`, or from `CLAUDE_CONFIG_DIR` if that is set.

To change something, write a `config.toml` into the [configuration folder](#folders), which is `~/.config/lustrum` unless you have changed it. `lustrum status` shows it. Everything in the file is optional:

```toml
[[source]]           # a Claude Code folder to collect from
name = "default"     # the name that what is already collected has
path = "~/.claude"

[[source]]
name = "wsl"
path = '\\wsl.localhost\Ubuntu\home\me\.claude'

[updates]
check = true         # false: don't ask GitHub for newer releases

[prices]
auto_update = false  # true: download newer prices every day

[prices.models."claude-example"]
input = 5.0          # dollars per million tokens
output = 25.0
cache_read = 0.5     # calls that need a rate you leave out get no cost
cache_write_5m = 6.25
cache_write_1h = 10.0
web_search = 0.01    # dollars per search
from = 2026-12-01    # optional; without it, applies to all dates
```

The name of a source matters: what was collected keeps it. Without a `config.toml`, that is `default`, so call your usual folder that. [Sources](#sources) says more.

`lustrumd` takes up a change within a few seconds, without a restart. If it can't understand the file, it goes on with what the file said before, and `lustrum status` says what is wrong. If it isn't running yet, it doesn't start, and [its log](#logs) says why.

## Sources

A source is a folder of Claude Code, as `~/.claude` is. Without any in `config.toml`, there is one, called `default`.

- **Once you name one, name them all.** The usual folder is then only collected if it is in the list.
- **To carry on with what was collected before,** call the usual folder `default`. A source with another name is another source, even with the same folder.
- **What was collected stays** when you remove a source, or point it at another folder. It keeps the source's name.
- **If the file names no source any more,** or is deleted or emptied, `lustrumd` goes back to the usual folder after a minute.
- **Changes in a source** are noticed by themselves. Where the system can't tell `lustrumd` about them, as in WSL and on network drives, it looks every 2 seconds. If it chooses wrongly, `mode = "watch"` or `mode = "poll"` in the source's entry decides it.
- **Beside its sources,** `lustrumd` reads Git's own files in the folders that your sessions worked in and those around them, to tell projects and worktrees apart. It writes nothing there.

Lustrum writes nothing to a source, apart from [the skill](agents.md#the-skill) if you ask for that.

### WSL

A Lustrum on Windows can also collect what Claude Code does inside WSL. Add both folders, with the name of your distribution and of your user there:

```toml
[[source]]
name = "default"
path = "~/.claude"

[[source]]
name = "wsl"
path = '\\wsl.localhost\Ubuntu\home\me\.claude'
```

Single quotes keep the backslashes as they are. [Agents](agents.md#agents-in-wsl) says how an agent inside WSL can ask Lustrum.

## Prices

Lustrum comes with the prices of Claude models, each checked by a person. `lustrum prices list` shows them:

```console
$ lustrum prices list --limit 2
prices in use, in dollars per million tokens
 model              input  output  cache read  cache write 5m  cache write 1h  from (UTC)  origin
 claude-opus-5-6    $4.00  $20.00       $0.20           $5.00           $8.00  2026-12-21  bundled
 claude-sonnet-5-6  $2.00  $10.00       $0.10           $2.50           $4.00  2026-12-21  bundled
(42 more; --limit shows more)
no prices are known to start later
--json also gives web searches, long contexts, and multipliers for speed and region
```

- **From** is the day, in UTC, on which a price starts. A model's first price also covers calls before that day, so a price in use can have a day that is still to come.
- **Origin** is `bundled`, `downloaded`, or `override` for your own.
- **Order:** your own prices come first, and then the newest. Those that start later are listed below, soonest first.
- `unknown` stands for a rate that isn't known, and `*` for a model that costs more with a long context.

[How the numbers are worked out](numbers.md#where-the-prices-come-from) says which price counts when.

### Your own prices

An entry such as `[prices.models."claude-example"]` above sets what a model costs, for example if you have a discount. It replaces everything that Lustrum knows about that model's price from its date on. Calls in fast mode or limited to one region then get no cost, and calls with a long context cost the normal rates.

`input` and `output` are required. For several prices with different dates, write `[[prices.models."claude-example"]]`, with two brackets, once for each.

### Newer prices

Lustrum can download newer prices, which nobody has checked. That is off unless you turn it on:

```toml
[prices]
auto_update = true
```

`lustrumd` then downloads [LiteLLM's public price list](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json) from `raw.githubusercontent.com` at once, and again every 24 hours. If that fails, it tries again after an hour.

- **What it keeps:** only the prices of Claude models. A new price applies from the day it was first downloaded, so earlier costs stay as they are, unless their model had no price at all.
- **What it leaves out:** a price that can't be right, such as one that is ten times higher than before. The log names it.
- **If you turn it off again,** nothing more is downloaded, but the prices that were stay in use.

**To look for newer prices once,** whether or not this is on, run `lustrum prices update`. It says that it uses the network, waits for the download, and then says which models have new prices and which kept theirs because the listed one can't be right. If it fails, it says why, and the prices from before stay in use.

## Newer releases

`lustrumd` asks GitHub for the latest release of Lustrum a minute after it starts, and then every 24 hours. If that fails, it tries again after an hour. `lustrum status` and [the app](app.md#when-something-is-wrong) say when there is a newer one, with the command that installs it. Lustrum never upgrades itself.

To turn it off:

```toml
[updates]
check = false
```

`status` and the app then say nothing about releases any more. A copy with `LUSTRUM_HOME`, a development build and a build without a version never ask.

## What uses the network

| | When | What is sent |
|---|---|---|
| [Newer releases](#newer-releases) | A minute after each start of the service, and then every 24 hours, unless you turn it off | A request to `https://api.github.com/repos/DrBarnabus/lustrum/releases/latest`, or to where GitHub redirects that, with the name `lustrum`, and not even which version you have |
| [Newer prices](#newer-prices) | Only if you turn it on, or run `lustrum prices update` | A request for the price list, which says nothing about you or your computer |
| "What's new" in [the app](app.md#when-something-is-wrong) | When you click it | Your browser opens GitHub's page of the newer release |
| "Report a problem" in [the app](app.md#when-something-is-wrong) | When you click it | Your browser opens GitHub's form with the version, and your operating system and processor |

GitHub sees the address that a request comes from, as with any request. Lustrum's own requests go through the proxy in `ALL_PROXY`, `HTTPS_PROXY` or `HTTP_PROXY`, or the one in Windows' settings. It makes neither as long as it can't understand `config.toml`, or in the minute after the file stopped naming a source, unless you run `lustrum prices update`.

The install scripts download from GitHub too, when you run them. Nothing else uses the network.

## Folders

They are the same on Windows, macOS and Linux. `~` is your user folder, such as `C:\Users\<you>` on Windows.

| | Usual place | Has |
|---|---|---|
| Configuration | `~/.config/lustrum` | `config.toml`, and [the guide for agents](agents.md#the-guide) as `AGENTS.md` |
| Data | `~/.local/share/lustrum` | The database `lustrum.db`, a copy of it for faster answers, and `logs` |
| State | `~/.local/state/lustrum` | `folders.toml`, the app's `logs`, and what the app remembers: the filter in `app-filter.json`, and the place and size of its window in `app-window.json` |

`lustrum status` shows all three. [Backing up and moving the database](installing.md#backing-up-and-moving-the-database) is explained with the installation.

**Other places:** if `XDG_CONFIG_HOME` or `XDG_DATA_HOME` is set at the first start, the first two are the folder `lustrum` in there. That start saves the folders that it uses in `folders.toml`, with that of Claude Code, and every later one uses the same, even if these variables or `CLAUDE_CONFIG_DIR` have changed. To use the folders that they name now, run `lustrum service enable`, which also restarts a service that runs with others. It doesn't move the database. If a later start finds no database in the saved folder, it warns and creates a new one.

**A separate copy:** with `LUSTRUM_HOME`, Lustrum keeps everything in that folder, separate from the usual copy, with the data in `data` and the state in `state`. It still collects from `~/.claude`, unless `CLAUDE_CONFIG_DIR` names another folder at its first start. A `config.toml` in the copy's own folder can name others at any time. Such a copy can't be started at login. On macOS and Linux the path can have at most 80 bytes, because a socket is created in it.

**Not with `sudo`:** on macOS and Linux, `lustrumd` refuses to start as root if the user folder belongs to somebody else.

## Logs

| Of | Folder | Files |
|---|---|---|
| The service | `logs` in the data folder | `lustrumd.2026-12-31.log`, and `worker.2026-12-31.log` for the process that works out reports |
| The app | `logs` in the state folder | `lustrum-app.2026-12-31.log` |

There is a new file each day, in UTC, and the last 7 are kept. If the service fails before it knows the data folder, it logs to the state folder instead.

The logs have no titles, paths or prompts. With `LUSTRUM_LOG` set to `debug`, there are paths and titles in them, so look through them before you send them to anybody.
