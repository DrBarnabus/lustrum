# Security

## Reporting a problem

Please report it privately, not in an issue or a pull request: [report a vulnerability](https://github.com/DrBarnabus/lustrum/security/advisories/new), or choose "Report a vulnerability" on the repository's "Security and quality" tab. You need a GitHub account.

Say what happens, how to make it happen, and which version and system you saw it on. Don't send a real transcript, or text from one. Make up content that shows the same problem.

## What counts

Lustrum reads Claude Code's session files, which hold your conversations. Anything that lets their content out counts, for example:

- prompts, replies, thinking, tool inputs, tool results or file contents ending up in the database, a log or an error message. The database does keep the titles, paths, branch names and short tool descriptions that the [README](README.md#principles) names.
- another user of the same computer being able to ask `lustrumd` about your sessions, or to read what Lustrum keeps
- anything being sent over the network that the documentation doesn't mention

So does any other way in which Lustrum, or its install scripts, would let someone do what they otherwise couldn't.

## Supported versions

Only the latest release is supported. A fix comes in a newer one, and older releases aren't changed. If you build from source, check that the problem is still there on the latest `main`.
