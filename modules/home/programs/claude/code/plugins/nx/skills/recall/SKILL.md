---
name: recall
description: Find what was done, decided, or said in earlier Claude Code and Codex sessions with the memory tools (the `nxm` index). Load when the user points at past work ("last time", "how did we", "why did we pick", "지난번에", "전에 했던"), or before you redo, re-decide, or guess something that an earlier session may have settled.
---

# Recall

`mcp__nx__memory_search` searches every past session on this machine: prompts, replies, compaction summaries, subagent reports, commits, and the files each session edited or read. `mcp__nx__memory_show` opens a hit. Both read a local index; they cost no model tokens.

## When to search

- The user refers to earlier work, or asks why something is the way it is.
- You are about to redo a task, re-derive a number, or pick between options that look like they were weighed before.
- A file or setting looks deliberate and you want the reason before changing it: search with `file` set to its path.

Skip it for facts the repository or this conversation already holds.

## How to search

1. Pick rare words: names, paths, flags, error text, commit subjects. Common words ("fix", "update", "config") rank everything.
1. Run two or three variants before concluding: a synonym, the other language (the user writes Korean and English), a file name instead of a topic.
1. Narrow with `file`, `since`, `project`, or `kind` (`commit`, `user`, `summary`) when the first results are crowded. To list sessions rather than search them ("what did I use Codex for", "what happened last week"), leave `query` empty and pass only filters: the newest sessions come first.
1. Open the best hit with `memory_show` and read the turn around it before relying on it; a snippet can mislead. Pass only a session id to see a whole session in compact form.

## Reporting

- Cite what you used: the date, the session id (the 8 characters before the colon in a ref), and the commit hash when there is one. A title alone is not a citation.
- Say what the record shows, not what you infer from a snippet.
- When nothing matches, say so plainly and name the words you tried. Do not fill the gap with a guess.
