# The app

Open Lustrum from the Start menu, from `~/Applications` on macOS, or from the applications of your Linux desktop. `lustrum-app` in a terminal opens the same window. It starts the service if it isn't running, and what it shows keeps up with your sessions. Light or dark follows your system.

The window opens where you left it, with the same size, and maximised if it was. A window in full screen opens as an ordinary one. If its screen is gone, it opens in the middle of the main one. What the systems do differently:

- **Windows:** a window that was snapped to a side opens at that place and size, but no longer as a snapped one.
- **macOS:** a zoomed window only keeps its place and size.
- **Linux with Wayland:** the system chooses the place. Only the size comes back, and whether the window was maximised.

[How the numbers are worked out](numbers.md) says what each number means, and what `≥`, `*` and "at most" stand for. The numbers in the pictures are made up.

## Overview

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/overview-dark.png">
  <img alt="The Overview: headline numbers, the cost per day by model, breakdowns, active time by weekday and hour, sessions at once, and a line with the running sessions" src="pictures/overview-light.png">
</picture>

What you used in a period, against the period before: cost, tokens, active time, sessions and cache hit rate. Below that:

- the cost over time, by model or project
- breakdowns by project, model and subagent type
- when you work, and how many sessions ran at once
- which sessions run now

**A click leads on:** one on a headline number or a part of a chart opens the sessions behind it, and one on a row of a breakdown narrows the filter to that row. If more than one session runs, "Show all" beside them leads to Live.

## Live

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/live-dark.png">
  <img alt="Live: a card for a session that waits and two for busy ones, and beside them what the chosen session does" src="pictures/live-light.png">
</picture>

A card for each running session, those that wait for you first, with what it is doing, its model, the size of its context and its cost so far. Beside the cards is what the chosen session does as it happens: turns, tool calls, subagents and compactions. A click on one of those leads to its place in the session's timeline.

## Sessions

Every session that the filter lets through, with the most costly first. A click on the head of a column sorts by it. Each row counts only what passes the filter. A click on a row, or `Enter`, opens the session.

## A session

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/session-dark.png">
  <img alt="A session: its totals, the timeline of the main thread and five subagents with the size of the context below, and tables of its tools, subagents and findings" src="pictures/session-light.png">
</picture>

It opens from the list of sessions, a running session, a call, a finding or a compaction. This page always shows the whole session, whatever the filter says:

- **The totals,** with the [unattributed cost](numbers.md#compared-with-what-claude-code-records), which is what Claude Code recorded beyond what Lustrum worked out
- **The timeline** of its threads: when they worked, their tool calls and compactions, and the size of the context below. In a very large session it leaves out some of the shorter calls, and says how many.
- **Its tools and subagents.** A click on a tool opens it on the page of tools.
- **Its [findings](numbers.md#findings).** A click on one leads to the calls involved.

"Show transcript file" leads to the session's file, as long as Claude Code keeps it.

| In the timeline | |
|---|---|
| Zoom | `Ctrl` and the wheel, `+` and `-`, or the handles of the strip above it |
| Move sideways | `Shift` and the wheel, or `Shift+Left` and `Shift+Right` |
| Show the whole session again | `Ctrl+0`, or "Fit" |
| See the numbers of a call | Click it |
| Go from call to call | The arrow keys, `Home` and `End` |

The keys work once the timeline has the focus, for example after a click on a call. `Ctrl+0` works on the whole page. On macOS it is `Cmd` instead of `Ctrl`.

## Tools

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/tools-dark.png">
  <img alt="Tools: a table of all tools, and beside it Bash with its calls per day, its commands and its slowest calls" src="pictures/tools-light.png">
</picture>

Every tool with its calls, failure rate, times and result sizes, sorted by any column. The chosen one has beside it, or below in a narrow window:

- its calls or its p95 time per day
- the commands, files, skills, subagent types or hosts that it was called with
- its slowest, failed and denied calls, and those with the largest results

A click on a day narrows the filter to that day, and one on a call opens it in its session.

## Efficiency

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="pictures/efficiency-dark.png">
  <img alt="Efficiency: charts of the cache hit rate, the compactions and the failed tool calls, and below them the findings by rule" src="pictures/efficiency-light.png">
</picture>

Three charts, and the [findings](numbers.md#findings) of all sessions by rule, with the most that could have been saved.

| A click on | Opens |
|---|---|
| A day of the cache hit rate | The sessions of that day, the lowest rate first |
| A compaction | Its place in the session |
| A day of the tool calls that failed | The tools of that day, the highest failure rate first |
| A finding | Its place in the session |

## The filter

The filter at the top applies to every page but that of a session: dates, projects, models, branches, worktrees, and sources if there is more than one. Live only uses projects and sources. Clicks can also add what the filter itself doesn't offer: one on the chart of active time by weekday and hour adds both, one on an hour of another chart that hour, and one in the breakdown by subagent type that type, or the main thread. What is set shows as chips that you can remove, and it is there again at the next start.

## Back, Forward and other keys

Back and Forward lead through what you have opened and clicked, each time with its filter, like in a browser. They are at the top of the window, and on the side buttons of a mouse.

| | Windows and Linux | macOS |
|---|---|---|
| Back, Forward | `Alt+Left`, `Alt+Right` | `Cmd+[`, `Cmd+]` |
| Go to any page, project or session by name | `Ctrl+K` | `Cmd+K` |
| Go to a page | `Ctrl+1` to `Ctrl+5` | `Cmd+1` to `Cmd+5` |
| Go to the filter | `Ctrl+F` | `Cmd+F` |
| Close what is open, let go of what is selected in the timeline, or of a command, file or the like on Tools, or go back from a session | `Esc` | `Esc` |

Everything else can be reached with `Tab`, the arrow keys and `Enter` too. Hover over a control to see its key.

## When something is wrong

At the bottom left, the app says whether the service is up to date, importing, in trouble or out of reach. A click there names each problem and what to do about it.

If there is a [newer release](configuration.md#newer-releases) and nothing else to say, "Update available" is shown there. A click shows the version that you have, the command that upgrades it, "Copy command", and "What's new", which opens the page of the release in your browser. The app doesn't upgrade itself. After an upgrade, close the window and open it again. While the app has something else to say there, a click shows the newer release too.

Below that are the version of the app and "Report a problem", which opens a form on GitHub in your browser. Opening it tells GitHub only the version, and your operating system and processor. Nothing is published until you send the form.

The app has [a log](configuration.md#logs) of its own. If it falls over, the last lines say where in its code, and also why if it couldn't start.
