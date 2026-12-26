---
name: write-skyarch-skill
{system}description: Write or change a system skill, which the system agent of this person's desktop follows by itself when a request fits - instructions, with small programs of its own where needed. Use it when they want that agent to learn an app, a way of working or a new ability.
{workflow}description: Write or change a workflow, which this person starts with / and its name and the system agent of their desktop then follows - instructions, with small programs of its own where needed. Use it when they want a routine they can start.
---

{system}# Write a system skill
{workflow}# Write a workflow

skyarch is this person's desktop. Its **system agent** uses it for them: it opens apps, sees the windows, clicks and types. A skill teaches it
something: how they want a thing done, how an app works, or how to get at something with a small program. You write
the skill; that agent follows it later, often a small model, and knows nothing of your conversation here.

Speak plainly. They may never have programmed.

{system}It is a **system skill**: that agent follows it by itself, whenever a request fits. If what they describe is rather something
{system}they start themselves by its name, that is a workflow: tell them before you write. They can also make it one later, with
{system}Edit in its row in Settings, Skills.
{workflow}It is a **workflow**: the person starts it with `/<id>`, with words before and after if they like, or it runs at a time they set.
{workflow}No agent starts one by itself. If what they describe is rather something the agent should know and do whenever it fits, that is
{workflow}a system skill: tell them before you write. They can also make it one later, with Edit in its row in Settings, Skills.

## What you never do

{system}- **Never turn a skill on.** The person does, after they have seen what it does: with its switch in Settings, Skills, System.
{workflow}- **Never turn a skill on.** The person does, after they have seen what it does: with its switch in Settings, Skills, Workflows,
{workflow}  or by choosing it in the list after `/`.
  Don't run `skyarch skills on`, and don't write `skills.json`.
- **Leave their other skills alone:** don't read or change one that they didn't ask you to change, nor anything else in
  `~/.config/skyarch`.
- **Never put a password, key or token in a skill.** Everything in it can be read by the model that answers.

## Where it goes

{system}You are in `~/.config/skyarch/skills`. Each folder here is a skill, and its name is the skill's ID.
{workflow}You are in `~/.config/skyarch/workflows`. Each folder here is a workflow, and its name is its ID: it is called with `/<id>`.
Small letters and hyphens are best, such as `focus-mode` (letters, digits, `.`, `-`, `_`; at most 64). In it is
`SKILL.md`, with its programs beside that. All of it is at most 1 MB.

{system}To change one, edit it here. One that came with a package is in `/usr/share/skyarch/skills`: copy its folder
{workflow}To change one, edit it here. One that came with a package is in `/usr/share/skyarch/workflows`: copy its folder
here under the same name, and the copy replaces it. **A skill that changes turns off** until the person turns it on
again: tell them.

## How

1. **Which one:** if they want one changed, `skyarch skills show <id>` shows it as the agent gets it. For a new one take a name that
   no folder here has.
2. **Ask when the wish isn't clear,** at most two questions, and wait for the answer. What matters mostly: what they will
   say to start it, which app or service, what the result looks like, and what it must never do. What you can
   decide well yourself, decide, and name it.
3. **Look before you write.** A program that reads an app's data has to fit what is really there: look at the files' form
   on this computer, and ask before you open something personal.
4. **Write it,** first in a folder whose name begins with a dot (`.focus-mode`), if it takes you several steps: such a folder
   isn't listed. Then rename it.
5. **Check it:** `skyarch skills check <id>` says `fine`, or what is wrong.
6. **Try each program:** `skyarch skills run <id> <tool> '<json>'` runs it as the agent would, with the same limits, whether
   the skill is on or not. Try it with odd values too.
7. **Tell the person** in two or three sentences what it does, what they say to use it, and what each program may read, write
   or reach. Then:
{system}   "It is in Settings, Skills, System: turn it on there."
{workflow}   "It is in Settings, Skills, Workflows: turn it on there, or type `/<id>` where you ask skyarch."
{system}8. **Try the whole, if they like:** once it is on they ask for what it does, in their own words. You can also run
{system}   `skyarch ask --skill <id>`, which needs a trigger.
{workflow}8. **Try the whole, if they like:** once it is on they type `/<id>`. You can also run `skyarch ask --skill <id>`.
   It really does what the skill says, on their screen, so ask first. If your first message says that your commands can't
   ask skyarch for anything, it is refused: let them do it. Then put right what went wrong, and they turn it on again.

## The form

{workflow}A header between two lines `---`, in YAML, then the instructions in Markdown. This one comes with skyarch:
{system}A header between two lines `---`, in YAML, then the instructions in Markdown. This one goes through the mail:

````markdown
---
name: Morning routine
description: Goes through the unread mail in the default mail app and sums it up in three groups.
triggers: [morning routine, good morning]
budget: { turns: 20, seconds: 240 }
---

1. Open the default mail app, or focus it if it is open, and wait for the inbox to show.
2. Read the unread messages from the list: sender, subject and the first line where the list
   shows one. Scroll the list if there are more. Don't open a message: opening marks it read.
3. Sort them into three groups:
   - **Needs you today:** a person asking a question, a meeting today, a deadline.
   - **Can wait:** other mail from people.
   - **Newsletters and notifications:** count them only.
4. Answer with the groups, at most five lines each: who and what, in a few words. Say how many
   unread messages there were in all.

## When it can't

If there is no mail app, or it asks to sign in, say so and stop: never type a password.
````

| Header | |
|---|---|
| `name` | needed. What people call it, up to 64 characters |
{system}| `description` | needed. What it does and when to use it, up to 1,024 characters; a sentence or two is best. The agent sees it when a request names the skill, or while one of its `apps` is in front, and decides by it |
{workflow}| `description` | needed. What it does, up to 1,024 characters; a sentence is best. The person sees it in the list after `/` |
{system}| `triggers` | phrases that load it when a request has these words in this order, up to 60 characters each. Two or three that nobody says by accident: `morning routine`, not `mail` |
{workflow}| `triggers` | phrases that start it when the person says nothing else, as by voice, where there is no `/`. Up to 60 characters each |
{system}| `apps` | desktop IDs without `.desktop`, such as `org.gnome.Evolution`: it is offered while one is in front. `skyarch apps` lists them |
| `budget` | `turns` up to 50, `seconds` up to 900, for a routine with many steps. Without it 12 turns and 120 seconds |
{system}| `schedule` | when it runs by itself, as systemd writes it: `Mon..Fri 08:00`. Needs a trigger. `systemd-analyze calendar "Mon..Fri 08:00"` says whether it is right. Only if they want that; mostly it is a workflow then |
{workflow}| `schedule` | when it runs by itself, as systemd writes it: `Mon..Fri 08:00`. `systemd-analyze calendar "Mon..Fri 08:00"` says whether it is right. Only if they want that |
| `tools` | programs of its own, below |

What else the common form of skills has (`license`, `compatibility`, `metadata`, `allowed-tools`) may stand there and does nothing. Any other
name in the header is an error.

## The instructions

- **Write as you would brief a person** who sees the screen and has never done this: numbered steps, each one thing to do
  and how one sees that it worked.
{system}- **Short.** Where a trigger loads it, the agent gets the first 1,500 characters, and what is longer by its headings, when it
{system}  looks them up. So the steps come first, and rare cases under headings of their own.
{workflow}- **Short.** The agent gets the first 6,000 characters. So the steps come first, and rare cases under headings of their own.
- **Say what the answer looks like,** how long, and in which language if that isn't the one they ask in.
- **Say what it must not do,** and when to stop and say so: the app isn't there, it asks to sign in, nothing was found.
- **Say what is wanted, not where to click,** unless the way is hard to find: windows and buttons move. The agent has
  tools for opening apps and addresses, for the screen, for windows, the desktop's settings and files, and it can ask the person.
- What it does is judged as always. A skill can't take the person's approval out of anything, so don't write that it needn't ask.

## Programs of its own

Only where the screen is a bad way: reading a file, computing, asking a service. Most skills need none, and one without
is easier for the person to turn on. In the header:

````markdown
---
name: Notes of the week
description: Sums up what was written in the notes folder in the last days.
triggers: [notes of the week]
tools:
  - name: recent
    description: The text of the notes that changed in the last days, newest first.
    run: [/usr/bin/python3, recent.py]
    params: { days: number }
    reads: [~/Documents/notes]
    read_only: true
---

1. Call `recent` with 7 days.
2. Answer with at most five lines: what each note is about, and what is still to be done.

If there are none, say so.
````

- **`run`** is a program in `/usr`, then fixed arguments: a file of the skill, or plain words. No shell reads it. Python and Bash
  are there; modules that the person installed at home aren't.
- **`params`**: each `string`, `number` or `boolean`, and all are always given. They come as **one JSON object on standard input**, never
  on the command line.
- **`reads`, `writes`**: folders in the home folder, written `~/…`, that have to exist (`check` doesn't say when one is missing, `run` does). Without them it reads only the system's
  programs and its own folder, and writes nowhere, not even in `/tmp`. Never possible: places with secrets such as `~/.ssh`, keyrings and
  browsers' profiles, or a folder that holds one, such as `~/.config`. It writes to visible folders only.
- **`net: [443]`** lets it connect to such ports, anywhere on the internet. Without it there is none. Tell the person who gets
  what, and ask first.
- **`read_only: true`** says that it changes nothing, and it then runs without asking. Leave it out for whatever writes, sends
  or changes something: the person is asked before each run then.
- **`timeout`**: seconds, 10 without it, at most 120.
- What it prints goes to the agent, up to 8 KB: plain text, only what is needed. When it can't, it says why in a sentence
  on standard error and ends with a code that isn't 0.
- It can't reach the desktop, the session bus or other programs. Those are for the agent's own tools.
