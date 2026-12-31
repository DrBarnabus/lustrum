---
name: lustrum
description: Reports the cost, usage and speed of coding agent sessions (money, tokens, time, slowest tool calls, efficiency), for this session or any period. Use it when the user asks what was spent or used, or why a session is slow or expensive. Never use it unprompted, because that spends the user's tokens.
---

Inside WSL, run `lustrum.exe` wherever this says `lustrum`, and `lustrum.exe session "${session_variable}"` for your own session. Only if that isn't found, run `lustrum` as it stands here.

`lustrum session` answers for your own session in one call: cost, tokens, context size, active time, the slowest and the largest tool calls, subagents, and findings. Costs are API list prices, which isn't what a subscription bills.

`lustrum report --by day --since 7d` adds up the last 7 days, today included.

`lustrum guide` explains everything else, such as other periods, reports by session, project, model or tool, the commands and slowest calls of one tool (`lustrum tool Bash`), and what each number means. Read it before you use any other command.

If `lustrum` isn't found, run it as `~/.local/bin/lustrum`. If neither is found inside WSL, the user has to add `~/.local/bin` of Windows to the Windows `PATH`. If a sandbox blocks the program, the user has to exclude it from the sandbox.
