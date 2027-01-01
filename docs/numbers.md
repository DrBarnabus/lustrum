# How the numbers are worked out

Lustrum adds up what Claude Code writes to its session files, by fixed rules. It never asks a model, and never guesses a token count.

Four kinds of number say less than they seem to:

- **A cost** is what the same work would cost at API list prices. On a subscription, it isn't what you pay. If you pay for the API by use, your bill should come close, apart from discounts and from calls that Lustrum can't see.
- **The time of a tool call** can include waiting, unless Claude Code recorded when the call really started.
- **An avoidable cost** is the most that could have been saved, not what would have been.
- **Active time** is partly an estimate, and isn't marked.

| Mark | Meaning |
|---|---|
| `≥ $1.50` | In the app: some of the usage has no known price, so the real cost is higher or the same |
| `No price`, or `-` for a cost | None of the usage has a known price |
| `*` after a time | It may include waiting for permission or for earlier tool calls |
| `*` after an avoidable cost | In the app: some findings aren't in the sum, because a price isn't known |
| `*` after a model in `lustrum prices list` | The model costs more with a long context |

On this page:

- A **thread** is the main conversation of a session, or one subagent.
- A **message** is one reply of the model, with the tool calls in it. What you write is a prompt.
- A **turn** is a prompt and all the work of the main thread that follows from it.
- A **model call** is one request to a model. Most messages take one, and some take several steps of one each.

## Tokens

**Tokens are the counts that Claude Code recorded for each message, and each message counts once.**

| Number | What it counts |
|---|---|
| Input | Tokens that were neither read from the cache nor written to it |
| Cache write | Tokens that were stored in the cache, for 5 minutes or an hour, at different prices. If the file doesn't say which, 5 minutes is assumed. |
| Cache read | Tokens that came from the cache |
| Output | Everything that the model wrote, thinking included |
| Total | All four added up |
| Cache hit rate | Cache read / (input + cache read + cache write) |
| Context size | Input + cache read + cache write of the latest message of a thread, or what Claude Code recorded for a compaction after it, which is [too low](#compactions). For a session, that of its main thread. |

- **Repeated records.** Claude Code often writes one message as several records, and repeats the same counts in each. Lustrum knows a message by its ID, so it counts once. A message in the files of two sessions counts for one only, normally the one that has it earliest.
- **Several steps.** Each step of a message sends the context again. All steps count as tokens, but the context size is only that of the last one.
- **Subagents.** Their tokens count towards the session that they belong to. A breakdown by subagent shows the main thread and each type of subagent apart, and its rows add up to the total.
- **Share,** in a session's table of subagents, is part of the session's cost. For a single subagent it includes the subagents that it started, which the cost beside it doesn't.
- **Claude Code's own requests,** for compactions, web fetches and web searches, count if Claude Code logged them. Older versions didn't.
- **Advisor calls** count too, under their own model. They aren't part of the context size.

## Cost and prices

**A cost is what the same model calls would cost through the API, in US dollars.** Lustrum calls it API-equivalent. A subscription doesn't charge for each of them, so there it is only for comparing. If you pay by use, compare it with your bill, but the bill is what counts.

Each model call is priced by itself: each kind of token times its rate, plus the web searches. The rates in this example are made up:

| | Tokens | Dollars per million | Cost |
|---|---|---|---|
| Input | 2,000 | 4.00 | $0.008 |
| Output | 1,500 | 20.00 | $0.030 |
| Cache read | 80,000 | 0.40 | $0.032 |
| Cache write, 5 minutes | 10,000 | 5.00 | $0.050 |
| **Total** | **93,500** | | **$0.120** |

If Claude Code wrote this message as three records, it still costs $0.12, and not $0.36. The context size is 92,000 tokens, and the cache hit rate 80,000 / 92,000 = 87.0%.

Some model calls cost more:

- **Long context.** Some models have higher rates once the input of a model call, cache included, is over a threshold. Then all tokens of that call take those rates.
- **Fast mode, or a limit to one region.** Both multiply the cost of the tokens, but not that of web searches.

### Where the prices come from

**Prices come from you, from Lustrum itself or from a public list.** `lustrum prices list` shows the present ones, when each starts and where it comes from:

1. **Your own,** from [`config.toml`](configuration.md#your-own-prices), come before all others from the day they start. Such a price replaces all that Lustrum knows about the model: a long context then costs its normal rates, and fast mode or a limit to one region leaves a model call without a price.
2. **Bundled** ones come with Lustrum. A person has checked each of them.
3. **Downloaded** ones come from LiteLLM's public price list, which nobody has checked for Lustrum. They are used once you turn that on or run `lustrum prices update`, and stay in use if you turn it off. The list has no dates, so such a price starts on the day it was first downloaded. Model calls between the real change and that day keep the earlier price.

Of the bundled and downloaded prices that have started, the latest counts. If two start on the same day, it is the bundled one.

**Prices have dates.** A model call takes the price that Lustrum has for the moment when its message began. A price starts at 00:00 UTC on its day, and the first known price of a model also covers everything before it. Lustrum only works out stored costs again if a price is corrected, if you set, change or remove one of your own, if a model gets its first price, or if it only learns of a price after the day on which that started.

### Usage without a price

A model call has no price if its model or any rate that it needs isn't known. Lustrum then leaves the whole model call out of the cost. Its tokens still count, and are also shown as unpriced:

- **In the app,** a cost that lacks something starts with `≥`. The large cost on the Overview has a line below it instead, with the number of tokens without a price.
- **On the command line,** the cost is that of the priced model calls alone. A line below says how many tokens aren't in any cost, and tables get a column `unpriced`.

Reports by tool have no cost, because one message can call several tools.

### Compared with what Claude Code records

Claude Code can record a total cost of its own for a session. Where the two can be compared, Lustrum shows the difference, but never changes a cost by it:

- **In the app,** a session has an **Unattributed cost**: the recorded total less what Lustrum worked out, so it is negative if Lustrum has more.
- **`lustrum session`** says how much more or less the agent itself recorded, if there is a difference.

The recorded total can be higher, because Claude Code also makes requests that we have found in no session file. The two are only compared if nothing in the session is newer than the total or from before it began, if all costs are known on both sides, and if none of the session's models has a price of your own. Otherwise the app says "Not known".

If Lustrum has over 1% more than Claude Code recorded for a model, in any kind of token, web searches or cost, `lustrum status` and the app ask you to report it. Too many tokens or searches mean that Lustrum counted something wrongly. The recorded cost is Claude Code's own figure, so a difference in cost alone can also come from the price on either side.

## Active time

**Active time is when the main thread or any subagent was working. Moments when several worked at once count once, also across sessions.** For the main thread, the time between a turn and the next prompt doesn't count.

- **A turn of the main thread** counts for as long as Claude Code recorded that it took. Lustrum can't see what that includes, such as waiting for you. Anything from before the turn's start is left out, and work after the last recorded time is added by the next rule, from the first event after it.
- **A turn without a recorded time,** such as one that was interrupted or still runs, **and all work of subagents** count from one event to the next. Events are a prompt, the records of a message, the start and end of a tool call, and a compaction in a subagent. A gap of over 5 minutes is left out as a whole.
- **A longer gap counts only if something is known to have run through it:** a message still being written, or a tool call that finished and whose start was recorded. Tool calls that wait for you or for a subagent don't fill one.

An example:

| Time | What happened | Counts |
|---|---|---|
| 10:00:00 to 10:04:30 | First turn, for which Claude Code recorded 4m 30s | 4m 30s |
| 10:02:00 to 10:06:30 | A subagent works in the background, never quiet for over 5 minutes | 2m 0s more, because the rest overlaps |
| 10:06:30 to 10:20:00 | Nothing, until your next prompt | |
| 10:20:00 to 10:20:30 | Second turn, which is interrupted later and so has no recorded time. A message calls `cargo build`. | 30s |
| 10:20:30 to 10:29:30 | The build, whose result comes at 10:29:30. Its start wasn't recorded. | Nothing, because the gap is 9 minutes |
| 10:29:30 to 10:30:00 | The last message | 30s |

The active time is 7m 30s. The main thread has 5m 30s of it and the subagent 4m 30s, which is more than the total because they overlap. If Claude Code had recorded that the build started at 10:20:45, those 9 minutes would count as well, and the active time would be 16m 30s.

So where no time was recorded, active time can miss a long command, or include a pause of up to 5 minutes, such as a wait for your permission.

- **Rows can add up to more than the total,** because work at the same moment counts in each of its rows.
- **Combined,** beside subagents, adds up the time of each, overlaps included.
- **In all,** on a session's page, is the time from the session's first event to its last, pauses included.
- **Most sessions at once** is the highest number that were active at the same moment of the hour, day or longer time that a bar stands for.
- **By model, branch or skill,** work belongs to the latest message before it in the same turn or subagent, or to the first one if there is none before it.

## Tool time

**The time of a tool call runs from its start to its result. It is exact only if Claude Code recorded the start.**

- **Exact:** the call started once it was allowed to, so waiting for permission or for earlier calls isn't included. A tool that asks you something still waits for your answer.
- **Estimated, marked `*`:** the time runs from when the message with the call was written. The timeline and Live say "may include waiting" instead.

In the example above, the build took `9m 0s*`, or 8m 45s with its start recorded at 10:20:45.

A sum or percentile has the `*` as soon as one of its calls wasn't timed exactly. `lustrum report --by tool`, `lustrum tool` and the chosen tool on the Tools page of the app also give the p50 and p95 of the exactly timed calls alone, and how many there are.

| Number | What it counts |
|---|---|
| Calls | Every tool call that started in the period, also those denied or not finished. The command line says how many are unfinished if there are any. |
| Failure rate | Failed / (succeeded + failed). A tool call failed if Claude Code marked its result as an error. |
| p50, p95 | At least half of the calls, or 95% of them, took at most this long. It is always the time of a real call. |
| Results | The size of what the tools returned, in bytes. 1 KB is 1,000 bytes. An image counts as the text that it is encoded in, which says little about its tokens. |

- **Denied calls** are those that you or a rule refused, and those that you stopped while they ran. They are counted apart, and have no part in times, sizes and the failure rate.
- **The slowest calls** in `lustrum session` leave out tools that wait for you or for a subagent. A report by tool and `lustrum tool` include them.

## Findings

**A finding says that a session crossed a fixed threshold. It is a place to look at, and no proof that something was wrong.** The thresholds can't be changed.

| Rule | In the app | Found if | One finding covers |
|---|---|---|---|
| `low-cache-hit` | Low cache hit rate | A message with a context of over 100,000 tokens read under 50% of it from the cache | All such messages of a thread |
| `slow-tool` | Slow calls | An exactly timed tool call took over 2 minutes | All such calls in a thread of one tool with the same descriptor |
| `oversized-result` | Very large results | A tool returned over 100 KB | Every such result of that tool in a thread |
| `repeated-failure` | Failures in a row | Calls of one tool with the same descriptor failed 3 times or more, with no success of such a call in between | One such row in a thread |
| `context-pressure` | Several compactions | A session had 2 compactions or more, those of subagents included | The whole session |
| `repeated-read` | Repeated reads | A thread read one file 4 times or more, with results of the same size and no edit in between | One file and size of result in a thread, up to the file's next edit |

A **descriptor** is the short description of a tool call that Lustrum keeps, such as `cargo build`, a file, a skill or the host of a web page. It isn't the whole command, so two builds with different options count as the same. So do calls of a tool for which no descriptor is known.

What the rules leave out:

- **`low-cache-hit`:** the first message of a thread, and the first after a compaction, because neither can be expected to find its context in the cache. If a message has several steps, its context is that of the last one, and the share read from the cache is over all of them.
- **`slow-tool`:** estimated times, and tools that wait for you or for a subagent.
- **`oversized-result`:** image files that were read (PNG, JPEG, GIF and WebP). Images from other tools count.
- **`repeated-failure`:** denied and unfinished calls, which neither count nor end a row. Other calls in between don't end it either.
- **`repeated-read`:** reads that failed. Once any thread of the session has edited the file, counting starts again. Lustrum only notices edits by Claude Code's own editing tools, so a file that a script or an MCP server rewrote looks unchanged.

### What "avoidable" means

Only `low-cache-hit` has a cost. It is what the tokens that didn't come from the cache cost above the price of reading them from there.

With the made-up rates from above, take a message whose whole context of 120,000 tokens was written to the cache for 5 minutes, and nothing was read from it. Writing cost $0.60, and reading would have cost $0.048. So at most $0.552 was avoidable, shown as "at most $0.55".

It is "at most" because some of those tokens may have been new, and could never have come from the cache. If one message has no price, the finding has no avoidable cost. The other rules never have one, because it could only be guessed.

The cache expires if it isn't used for 5 minutes, or for an hour if it was written for that long. If any messages of a finding came too late for it, the finding counts them. Lustrum compares when a message and the one before it began, so the time also contains any long answer or tool call. Being late needn't be why the cache wasn't read.

### Which findings are shown

**Every finding that touches the period and the filter counts, and the list starts with the highest avoidable cost.**

- **At most 100** are listed, in the app for each rule as well as for all together, or 10 on the command line unless `--limit` says otherwise. Those without a cost come last, by how many tool calls, messages or compactions they have. The totals by rule count all.
- **To touch them,** a finding overlaps the period, something involved passes the filter, and its session has a message, or one of Claude Code's own requests, in the period that passes it too. It is shown whole, so its cost can be more than was spent there.

### Compactions

The Efficiency page counts the compactions in the period and has a dot for each, at the size of the context just before it. The **median size** is the one in the middle, always that of a real compaction. Only the latest 1,000 have a dot, and none whose size isn't known.

**The size after a compaction is too low.** It is the figure that Claude Code records, and we don't know what that leaves out: in the 70 compactions that we checked, the next message had about twice as much or more. Lustrum shows it as the context size until the next message, usually for a few seconds. In the graph of a session's timeline, the context falls to it and then rises again.

## Days and time zones

**A day is a day in your system's time zone,** also when it has 23 or 25 hours. If the name of the time zone can't be told, days are in UTC, and the command line says so.

- **Tokens and costs** belong to the moment when their message began, even if it ended after midnight.
- **A tool call** belongs to the moment when it started, exact or estimated.
- **Active time** is split at midnight.
- **A session** counts on each day on which one of its messages, or of Claude Code's own requests for it, began. In a total it counts once.
- **`--since 7d`** is today and the six days before.
- **The period before,** which the Overview compares with, has as many days, and stops at the same time of day if the period includes now.

## What Lustrum can't know

**Lustrum only knows what Claude Code wrote to its files.**

- **What you pay,** because it doesn't know your plan, discounts or limits.
- **What is in no session file.** Some requests of Claude Code seem to be recorded nowhere. Sessions on another computer are missing unless their folder is a source, and so are those deleted before Lustrum first read them. What it has read, it keeps.
- **What is still going on.** A running session is only as complete as its files, and a long command only counts as active time once it has finished. During an import, numbers can be too low, and the command line warns about it.
- **What a newer Claude Code writes.** Lustrum skips records that it doesn't know, and `lustrum status` lists their types.
