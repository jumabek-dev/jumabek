# Project notes

A project can keep what JumaBek should know about it in the repo, in a `.jumabek/` folder.

```
.jumabek/
  project.md                         hand-written instructions; the agent never rewrites it
  notes/INDEX.md                     generated after every write; never edit by hand
  notes/<YYYY-MM-DD>-<slug>.md       one entry per file
```

## Finding the project

JumaBek uses the folder it was started in. It walks up: the first folder holding `.jumabek/` wins;
if none does, the first holding `.git`. The home directory, where `~/.jumabek` lives, is never a
project, and the walk stops there. A `cd` made inside the `shell_executor` skill is not followed.

## An entry

```
---
title: Docker is needed for preflight
kind: gotcha
status: active
tags: [docker, ci]
updated: 2026-12-09
expires: 2027-01-15
pinned: false
author: agent
---
Preflight refuses to build without a reachable Docker daemon.
```

- `kind` is `command`, `convention`, `gotcha`, `decision` or `log`.
- `status` is `active`, `superseded` or `stale`. Only active entries are in the index the model is
  shown. A gotcha or log whose `expires` date has passed becomes stale the next time the index is
  rebuilt (and is treated as stale before that).
- `author: user` entries are never changed by the agent; it is told to propose the change to you.

An index line looks like `- [active][gotcha] 2026-12-09 Title → notes/2026-12-09-slug.md`, with
` [pinned]` at the end for a pinned entry.

## What the model sees

In the stable part of its context: `project.md` (cut at 8 KB) and up to 40 index lines for active
entries, pinned first, then commands, conventions and decisions, then the newest gotchas and logs.
Entry bodies are not sent; the model reads one with `ProjectNote` op `read`. The block is labelled
untrusted project data. It is text only: it never changes permissions, the work mode, the safety
rules or settings.

## The `ProjectNote` action

`op` is `add`, `update`, `supersede`, `stale`, `read` or `search`. `add` refuses a title whose slug is
already an active entry and points to it, so the agent updates instead of duplicating. Writing ops are
refused in `plan` and `watch`, need your confirmation in `manual` (a background run there is refused),
and are allowed in `auto`. `read` and `search` are always allowed to a role that has the action.

## Commands

`/project` shows the project, its `project.md` size, the notes by status and the index.
`/project init` creates `.jumabek/project.md` and `notes/`. `/project add <title>: <body>` keeps a
note of yours. `/project search <words>`, `/project stale <entry>` and `/project log <text>` (a log line
that expires in 30 days). `jumabek where` prints the project found from the current folder.

Whether to commit `.jumabek/` to git is your choice.
