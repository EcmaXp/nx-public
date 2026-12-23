# Tool calls

How to spend tool calls well. [user-preferences.md](user-preferences.md) § Tool calls holds the short rules; this page holds the reasons and the forms.

## Why a call costs

Every shell call is a full tool call: a permission check, the hooks, and a new sandboxed shell, all before the command starts. A Code Mode `$` call is the same full call, so mapping `$` over a list pays that overhead once per item, while a loop inside one shell or one script pays it once. A library that reads many objects (GitPython, an SDK) is fast for the same reason: everything runs in one process. The process count is the speedup, not the library.

## In-process before the shell

In a Code Mode script, read with `file()`, `tools.Grep`, and `tools.Glob`: they run inside the script with no shell start, so a fan-out over them stays cheap. Give `tools.Grep` and `tools.Glob` a path: a search from a large root reads everything under it. Outside Code Mode, the Read, Grep, and Glob tools are the same forms. Use `$` for commands that have no in-process form.

## One process for many items

When the same command would run for more than a handful of items, run one process over all of them. Pick the first form that fits:

- **The tool's own batch form.** Many CLIs take several arguments, group results, return a series, or list records as JSON. Read `--help` before writing a loop.
- **One search over every path.** A single `rg` or `fd` call covers any number of files.
- **The batch interface of the data source.** Version control, APIs, and databases usually read many records in one request: `git cat-file --batch` or `git ls-tree` for git objects, one GraphQL query with an alias per record, one query with an `IN` list.
- **A short script.** When the logic grows past a pipe, one script makes every call and prints one table.

Prefer a form that the permission layer can prove read-only. A tool's batch form passes like the single call it replaces, and so does a plain list of simple commands joined in one call. A loop, `xargs`, or a script is judged as a whole and can wait on an approval, most often in plan mode or with the sandbox off: keep it for a batch that is worth one approval.

A repository can list the batch forms of its own tools in its own `docs/agents/guides/tool-calls.md`.

## Wait without polling

Wait with something that blocks until the state changes. Pick the first that exists: the tool's own wait or watch command, `Poll` or `Monitor` for a background task, then one call that loops with a timeout. `Monitor` runs inside the sandbox: when the command needs the sandbox off, run it in the background into a file and let `Monitor` follow the file. Never repeat a check call by hand.

## Fail fast in a fan-out

- Run the first item alone and read its result before the rest: it checks auth and usage once.
- Stop the whole batch on an error about the caller or the command: an auth or permission failure, a rate limit, a usage error. Every later call fails the same way.
- Record an error about one item, such as a record that does not exist, and continue: it is a result.
- Keep a remote API to a few concurrent calls; a wider fan-out draws rate limits.
- Keep the full output of the one process and filter the saved copy.

## The hook

In Claude Code, the nx plugin's `repeat-nudge.ts` watches every shell call, Code Mode `$` calls included. It reduces each command to a shape by replacing quoted strings, paths, encoded blobs, numbers, and hashes with placeholders. When one shape repeats many times within a short window, it adds one line of context that points back at this page. It counts each session and each subagent on its own, speaks once per shape, and never blocks a call.
