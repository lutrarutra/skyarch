# Security

skyarch is a development version made by one person. There is no stable release, and only the newest state of `main` gets fixes.

## Report a problem

Please report it privately on GitHub: **Security**, then **Report a vulnerability**. Don't open a public issue for it. Say what someone
could do with it, the steps, and the commit you tried. There is no fixed time for an answer, and no reward.

Something that is listed below is known, but a way to make it worse, or a good idea against it, is welcome.

## Known risks

**The agent**

- **It can do something you didn't expect.** It works with your apps, your files and the accounts you are signed in to. Models make mistakes,
  and some of them can't be undone.
- **What it reads can trick it.** A web page, a mail or a document can hold text that is meant for the agent. skyarch marks such text
  as untrusted and asks before some actions. That doesn't stop every trick.
- **A tricked agent can still get a program started.** Installed programs start without a question. Agreeing to a new one doesn't
  cover what that program reads or starts later. What runs as you can do what you can do, also ask the keyring for your keys.

**The cards that ask you first**

- **They know buttons by English words.** "Delete" or "Pay" asks. The same button in another language may be pressed without a question, and so may one
  that has only an icon and no name.
- **Enter in a chat app sends without a card,** where the field is known to be a text field. A button named "Send" does ask.
- **Your own programs could answer a card,** or fake your keys. The cards hold the agent back, not other software that runs as you.
- **Text can land in the wrong window** if another one takes the keyboard at that moment, a password field among them.

**Money and privacy**

- **Hosted models can cost a lot.** A request is limited in steps and time, but skyarch has no limit on what you spend. Set one at your provider.
- **Hosted models get what the agent sees:** your request, text from windows, and pictures of the screen. They get what a local model gets, nothing is held
  back for being private. So these can go to your provider too:
  - names of files and folders, when a request speaks of downloads or recent files, or the agent looks for one,
  - the beginning of text files in your home folder that the agent reads, and lines it finds in them. Places such as `~/.ssh`, keyrings and browser profiles
    are left out,
  - the first 300 characters of `~/.config/skyarch/about.md` with every request, and the rest when the agent looks it up.
- **A local model doesn't keep a chat on the computer.** Each chat is told of the others: on the same workspace with every request, elsewhere when its agent
  looks them up. It gets what you asked there, which apps it uses, and up to 160 characters of the answer, until 10 minutes after that chat's request
  ended. If one chat uses a local model and another a hosted one, the hosted one gets that too.
- **OpenCode leaves traces of finished chats on the disk.** skyarch deletes each chat when it ends, but text of it can stay in OpenCode's database file
  until it is overwritten.
- **A local model answers other programs.** While one is loaded, llama.cpp also listens on a second port of this computer, without a key. Programs here can use
  the model through it. Web pages are refused.
- **Developer agents run as you.** Claude Code, Codex and the others follow their own rules in a terminal, not skyarch's cards. Some are installed with
  their maker's own script.

**The computer**

- **Installing can cost you data.** The steps in [docs/mac.md](docs/mac.md) and the installers change the disk's partitions, and the one for PCs erases
  the disk or partition you choose. The installers have only been tried in virtual computers. Back up first.
- **A Mac set up that way has an unencrypted disk** on the Linux side.
- **The lock screen keeps people out, not programs.** What already runs goes on running, and any program of yours that isn't confined can open the lock.
- **The desktop can show for a moment on a locked computer:** for up to a second after the lock screen crashed and starts again. Nothing can be typed or clicked then.
- **After sleep the lock can be missing.** If the lock screen doesn't start, a key lights the screen and the computer can be used without the password. A
  bar at the top says that it isn't locked.
- **Confined programs can still change some things about files.** Antigravity can't read or write your files, and a skill's tools only those that the skill
  names. But both can see whether any other file is there, its size and dates, and change its permissions, dates and other attributes.
- **Any program of yours can open the microphone,** as on most Linux desktops.

More detail: [Safety policy](docs/architecture.md#safety-policy) and [known limits and decisions](docs/quirks.md).
