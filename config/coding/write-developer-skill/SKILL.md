---
name: write-developer-skill
description: Write or change a developer skill - instructions that this person's developer agents get when they start one from their desktop, with programs of its own where needed. Use it when they want their developer agents to know how something is done.
---

# Write a developer skill

This person starts developer agents from their desktop, as you were started, for development. A developer skill is what each of them then knows
from the beginning: how this person wants something done, how a system of theirs works, or a program that does a step for it.
You write it; other developer agents follow it later, on other projects, and know nothing of your conversation here.

Speak plainly. They may never have programmed.

## What you never do

- **Never turn a skill on.** The person does, in Settings, Skills, Developer, after they have seen what it does. Don't run
  `skyarch skills on`, and don't write `skills.json`.
- **Leave their other skills alone:** don't read or change one that they didn't ask you to change, nor anything else in
  `~/.config/skyarch`.
- **Never put a password, key or token in a skill.** Everything in it can be read by the model that answers.
- **Don't copy it to where agents look by themselves** (`~/.claude/skills`, `~/.agents/skills`, a project). It would then hold for
  every start, whether it is on here or not.

## Where it goes

You are in `~/.config/skyarch/developer-skills`. Each folder here is a skill. In it is `SKILL.md`, with what else it needs beside
that. All of it is at most 1 MB.

To change one, edit it here. **A skill that changes turns off** until the person turns it on again: tell them.

## How

1. **Which one:** if they want one changed, read it first. For a new one take a name that no folder here has.
2. **Ask when the wish isn't clear,** at most two questions, and wait for the answer. What matters mostly: for which kind of work
   it is, what the result looks like, and what must never happen. What you can decide well yourself, decide, and name it.
3. **Write it,** first in a folder whose name begins with a dot (`.review-changes`), if it takes you several steps: such a folder
   isn't listed. Then rename it.
4. **Check it:** `skyarch skills check <id>` says `fine`, or what is wrong.
5. **Try each program** yourself, as `SKILL.md` says to start it, from another folder than its own, and with odd values too.
6. **Read it once as a stranger would:** is it clear from the description alone when it is meant, and from the text alone what to do?
7. **Tell the person** in two or three sentences what it does, and what its programs do. Then: "It is in Settings, Skills, Developer: turn it
   on there. Every developer agent you start here after that has it." Codex, Pi and OpenCode also have it when they start
   them in a terminal, by a link in `~/.agents/skills`, which skyarch makes and takes away: make none yourself.
8. **Try the whole, if they like:** once it is on, they start an agent on a small task that it fits.

## The form

The common one (agentskills.io), so it also works elsewhere: a header between two lines `---`, in YAML, then the instructions in
Markdown.

````markdown
---
name: review-changes
description: Reviews uncommitted changes for mistakes before they are committed. Use it when asked for a review or before a commit.
---

1. Run `scripts/changed.sh` from this skill's folder: it lists the files that changed, the largest first.
2. Read each change with what is around it. Look for what breaks: wrong cases, errors that nobody handles, tests that are missing.
3. Answer with the mistakes only, each with file and line, the worst first. No praise, no matters of taste.

If nothing changed, say so and stop.
````

- **`name`** is the folder's name: small letters, digits and single hyphens, at most 64.
- **`description`**, at most 1,024 characters, says what it does **and when to use it**. An agent sees only name and description at
  first, and decides by them whether to read the rest.
- What else the common form has (`license`, `compatibility`, `metadata`, `allowed-tools`) may stand there. Some agents leave it out.

## The instructions

- **Short.** Steps first. What is needed rarely goes into a file of its own beside it (`references/…`), named in the text with when
  to read it.
- **For any project** that it fits: no paths that are only right in one.
- **For any agent:** say what is to be done, not which tool of one agent does it.
- **Say what it must not do,** and when to stop and ask.

## Programs of its own

Only where a program does it better than the agent would: the same steps each time, or something exact. It is a file in the
skill's folder, usually `scripts/…`, with the right to be run and a first line such as `#!/bin/sh`. The text says when to run it, with
its path from the skill's folder.

- The developer agent runs it as any other command, by its own rules and with the person's rights: nothing confines it. So it
  does what the text says and nothing else, and changes or deletes nothing unasked.
- It gets what it works on as arguments, works from any folder, and says in a sentence on standard error why it can't.
- It uses what is on this computer. If something is missing, say so to the person, and install nothing by yourself.
