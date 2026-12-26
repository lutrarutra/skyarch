# Shared models: which agent can use which model

2026-12-25. The idea: a service (OpenAI, Anthropic, Gemini, OpenRouter, another address) or a model
on this computer is added once, and every agent that works with it can use it. The condition: only
where the agent's maker documents it for users and no terms forbid it. No translating, no patched
file, no undocumented setting, no sign-in reused for another program.

**In short:** it works, and without giving the agents the key. A small gateway of skyarch's own,
on this computer only, takes the request with a token for one run, puts the real key in its place and
passes everything else on unchanged. All five agents document such an address, and all five worked
through it in a test. What doesn't work is a matter of language: Claude Code is for Claude only,
Codex speaks only OpenAI's Responses, Antigravity only Gemini.

**Built since**: the table (`skyarch_models::shared`), the gateway
(`crates/skyarch-gateway`, run by skyarchd), the pages Agents, API models and Local model in Settings, and all five
agents through the gateway. The shell's old window is gone. What follows is the research before that; where the
building found something else, it says so. No real service was asked yet: see
[One short run for each](#one-short-run-for-each) and [Known gaps](#known-gaps).

## Agent by service

**Run** = tried with the real program and the protocol of that service, against a stand-in server with
made-up keys. No real service was asked, so no real model's answers were seen. **Read** = documents only.

| | OpenAI | Anthropic | Gemini | OpenRouter | Another address (OpenAI-like) | Local (llama-server) |
|---|---|---|---|---|---|---|
| Claude Code | no: "Only works with Claude" | **yes**, run | no: "Only works with Claude" | no, see [Decided](#decided) | no: "Only works with Claude" | no: "Only works with Claude" |
| Codex | **yes**, run | no: "Doesn't work with Codex" | no: "Doesn't work with Codex" | **yes**, protocol run | only if it has Responses: "Too old for Codex" | **yes**, protocol run |
| Pi | **yes**, run | **yes**, run | **yes**, run | **yes**, protocol run | **yes**, run | **yes**, protocol run |
| OpenCode | **yes**, run | **yes**, run | **yes**, run | **yes**, protocol run | **yes**, run | **yes**, protocol run |
| Antigravity | no: "Only works with Gemini" | no: same | **yes**, run | no: same | no: same | no: same |
| skyarch's own | **yes**, in use | **yes**, in use | **yes**, over its Chat Completions; not run | **yes**, in use | **yes**, in use | **yes**, in use |

"Protocol run": the agent was run with the protocol the service documents, not with that service's own
quirks. llama-server itself wasn't run (it isn't on this computer).

### What the makers say

**Claude Code.** [LLM gateways](https://code.claude.com/docs/en/llm-gateway): "Any gateway that
exposes a supported API format works", and "Anthropic … doesn't support routing Claude Code to
non-Claude models through any gateway." So Claude models only. Address and token are
`ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` or `ANTHROPIC_API_KEY`
([connecting](https://code.claude.com/docs/en/llm-gateway-connect)). The page is written for a gateway
that an organization runs; it doesn't exclude one's own. [Legal and
compliance](https://code.claude.com/docs/en/legal-and-compliance): "Each end user must authenticate with
their own Anthropic API key, Claude subscription plan credentials, or 3P inference provider credential
(Amazon Bedrock, Google Cloud's Agent Platform, Microsoft Foundry)".

**Codex.** [Custom model
providers](https://learn.chatgpt.com/docs/config-file/config-advanced): "A model provider defines how
Codex connects to a model (base URL, wire API, authentication…)", with a proxy, Ollama on this computer and
Mistral as examples. [`wire_api`](https://learn.chatgpt.com/docs/config-file/config-reference):
"`responses` is the only supported value".

**Pi** (MIT). [models.md](https://github.com/earendil-works/pi/blob/v1.11.0/packages/coding-agent/docs/models.md):
"Use `models.json` when an endpoint speaks an API Pi already supports. This includes most Ollama, LM
Studio, vLLM, SGLang, and proxy deployments". It speaks all four protocols.

**OpenCode** (MIT). [Providers](https://opencode.ai/docs/providers/): "Override `settings.baseURL` to send
a catalog provider through a proxy or compatible endpoint", and "Custom" providers for the rest.

**Antigravity.** [Installing, the CLI](https://antigravity.google/docs/install): `modelProvider:
"gemini"` with `GEMINI_API_KEY`, and "To send model requests to a different Gemini-compatible endpoint,
set `GOOGLE_GEMINI_BASE_URL`". Nothing about other protocols or local models. Its
[terms](https://antigravity.google/terms) forbid "repurposing the Antigravity harness to act as a raw
model proxy", and allow "running the unmodified Antigravity harness through its supported interfaces".
Our gateway is the other way round: Antigravity asks through it, nobody asks through Antigravity.

### What the services speak

| | Messages | Responses | Chat Completions | Gemini |
|---|---|---|---|---|
| OpenAI | | yes | yes | |
| Anthropic | yes | | [for trying out only](https://platform.claude.com/docs/en/api/openai-sdk) | |
| Gemini | | | [yes](https://ai.google.dev/gemini-api/docs/openai) | yes (Google now calls it "legacy") |
| [OpenRouter](https://openrouter.ai/docs/api_reference/responses/overview) | yes | yes | yes | |
| [llama-server](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md) | yes | yes | yes | |

llama-server makes "no strong claims of compatibility", and needs `--jinja` for tools.
Google's Chat Completions address is the short way to Gemini for skyarch's own agent.

## What was run

Each agent in a box (bubblewrap) with its own home, no bus, no display and no network but its own
loopback; a name server in the box wrote down every name asked for. The stand-in answered the first
request with a call of skyarch's tool `observe` and the second with a fixed sentence.

| | Version | Straight to the service | Through the gateway | Other addresses it looked for |
|---|---|---|---|---|
| Claude Code | 2.1.352 | Messages | Messages | api.anthropic.com; none with `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` |
| Codex | 0.180.0 | Responses | Responses | none |
| Pi | 1.11.0 | all four | all four | none |
| OpenCode | 2.6.6 | all four | all four | models.opencode.ai (its list of models) |
| Antigravity | **1.6.4** | Gemini | Gemini | play.googleapis.com (telemetry) |

All 22 runs ended with the tool called once and the answer given, with no account signed in. The
downloads were checked against the makers' checksums, as skyarch does. The Antigravity tested isn't the one
skyarch installs on x86-64 (1.6.1), and it ran without skyarch's Landlock rules.

**Again with what was built**, on a Mac (ARM), the same versions, Antigravity with its Landlock rules: every agent
with every protocol it takes, 12 combinations, answered twice with one tool call through the real gateway, and the
key was in no agent's process. With a key the service refuses, each stopped after one request and said so.

Found while building:

- **Antigravity's `customModels` can't be used with an address.** With `GOOGLE_GEMINI_BASE_URL` set it wants the
  whole address in a path there. So it takes only the seven Gemini models it knows by name.
- **Antigravity 1.6.4 writes a file for each project** into `config/projects`; that folder is open to it and
  emptied before each conversation.
- **OpenCode, started several times at once in a new home, fails**: the starts race for its database. The first one
  runs alone now.

Seen on the way:

- **Tools beside skyarch's.** Claude Code: WebSearch, as today. Codex: reading MCP resources and, with
  a model it knows, `apply_patch` in its script tool. Antigravity: `read_file` and `manage_task`. Pi and
  OpenCode: none. These are the same with or without a shared model; what each may do is checked where
  it is today.
- **Codex and small models.** For a name it doesn't know it warns that "fallback metadata" can "degrade
  performance", and its first request is 23 KB before the person has said anything. A small local model will
  be slow and poor with it. The page should say "Better with a larger model".
- **A refused key.** Codex, Pi and OpenCode say so within seconds. Claude Code tries ten times and was
  still at it after 70 s. skyarch should end the run at the first `api_retry` with 401 and say "OpenAI
  refused your key".
- **A loop.** One Antigravity run, with a stand-in that called its tool wrongly, asked 1,129 times in 90 s.
  With a paid key that costs money: a limit of requests is worth having.

## The key: handed over, or kept behind a gateway

**Today** skyarch starts every agent with an empty environment, so that no key, address or proxy of the
person's own setup gets in; an `ANTHROPIC_API_KEY` there would also be billed in place of the plan. A
shared model changes that on purpose: skyarch itself sets the address and the secret, for that one process.

**Handed over**, the key is in the agent's environment. The test found it there in all five, and in four
of them also in the environment of the tool server the agent starts (all but Codex). A tricked agent could
read it and take it away.

**Behind the gateway** the test found the key nowhere: not in any agent's or tool server's environment,
arguments or files, nor in the gateway's own environment, arguments or log. The agents had only the
token.

### May one do that?

Nothing found in the terms forbids a person's own key behind their own gateway on their own computer, and
two makers recommend the pattern: OpenAI, "Requests should always be routed through your own backend server
where you can keep your API key secure"
([key safety](https://help.openai.com/en/articles/5112595-best-practices-for-api-key-safety)), and Google,
"run a backend proxy server to make the actual API calls"
([keys](https://ai.google.dev/gemini-api/docs/api-key)). What is forbidden is selling or passing on keys
or access ([OpenAI, 3.3 g](https://openai.com/policies/services-agreement/)), which this doesn't do. This is
a reading of the terms, not a lawyer's advice.

### The address, and who else could use it

`http://127.0.0.1:<port>`: none of the five documents a Unix socket for its model. Every program of this
computer can reach that address, Flatpak apps with network access too. So the gateway checks, all tested:

| Who asks | Answer |
|---|---|
| no token, a wrong one, one of a run that has ended | 401 |
| a web page (`Origin` or `Sec-Fetch-…` is there, also its `OPTIONS`) | 403 |
| a web page that gave its own name this address (DNS rebinding: another `Host`) | 403 |
| the right token, from a process that isn't the agent or started by it | 403 |
| another model than the one chosen | 403 |
| any other path: files, model lists, costs, `..` | 404 |
| more requests than the run may make | 429 |
| more than 64 MB | 413 |
| a service whose certificate nobody vouches for | 502, nothing sent |

### What it buys, and what not

- The key can't be read or carried off by an agent, its tools, or a file it leaves behind.
- A tricked agent can still use the chosen model while its run lasts, up to the limit. What it sends goes to
  the service the person chose, and to no other through this address.
- It doesn't hide the key from other programs of the same user that can ask the keyring. That is so today.
- A limit in money would need prices, which services change. A limit of requests, and of the tokens
  the services report, is honest and simple.

### How it behaves

Python draft; a Rust one will be smaller.

- **Streaming:** first part after 0.04 s of an answer that took 1.6 s: nothing is held back.
- **Pictures:** 20 MB arrived with the same size. Memory rose from 26 to 84 MB, since the draft
  reads the whole request to check the model's name.
- **Many at once:** 40 of 40 answered. 45 ms a request with a new TLS connection each time; the real one
  should keep connections.
- **Cancelling:** when the agent goes, the connection to the service is closed.
- **Errors:** status and words are passed on. If a service repeats the key in its error, it is blacked out.
  This is the only place where an answer is changed.
- **Log:** only refusals, with the path and the reason. The key comes in through a pipe. Not tested: a crash
  dump. The real one should forbid them (`PR_SET_DUMPABLE`), as a dump holds the memory.

### Local models through the same address

Tested with a plain-HTTP stand-in: same gateway, no key sent on. Agents then see one address for everything.

**Found on the way, for today's skyarch:** `config/systemd/skyarch-llama.service` starts llama-server
without a key and without `--cors-origins`. By its documentation the default is `*`: any web page open in
the browser may ask the local model and read its answers. Not tried here, since the server isn't
installed. A fix is small: `--cors-origins localhost`, and a key that only skyarch and the gateway have.

### Can the agent be kept from the rest of the internet?

Possible, nothing of it built:

- **Landlock**, which skyarch has for Antigravity, allows ports, not addresses. Today that is 443. With a
  shared model it could be the gateway's port alone, and 443 closed. It doesn't cover UDP, so names could
  still be asked for.
- **A network of its own** (namespace) is tight. Tried: a process in an empty network opens the
  listening socket and hands it to a process outside. Inside, that address works; other local ports and the
  internet don't, and nobody outside can reach it. That would also make the address the agent's alone.
- Not for an agent with a plan's sign-in, which needs its maker's servers. Claude Code's WebSearch runs at
  Anthropic and would keep working.

### Recommendation

The gateway for every agent and every shared model, in skyarchd's own code but a process of its own, since
skyarchd sees far more than it needs. The key itself is handed to no agent: all five take an address. The
question for handing it over (below) is drawn and planned, but **today no agent needs it**. It should
be built only when one comes that takes a key and no address.

## Decided

Decided on 25 December: Claude Code with OpenRouter no (1); Claude Code through the gateway with the
person's own Anthropic key yes (2); the billing words are shown where a Gemini key is added (3); 200 requests, then the
person is asked (4).

1. **Claude Code with OpenRouter.** OpenRouter [documents
   it](https://openrouter.ai/docs/cookbook/coding-agents/claude-code-integration), Anthropic's list of allowed
   credentials doesn't name OpenRouter. By "not against the terms" this is a no, and the table says so.
2. **Claude Code through our gateway.** The documents describe gateways of organizations. Nothing excludes a
   person's own with their own Anthropic key, so skyarch takes it as allowed. Anthropic hasn't been asked.
3. **Gemini without billing.** [Google's terms](https://ai.google.dev/gemini-api/terms): people may read what is
   sent, "Do not submit sensitive, confidential, or personal information to the Unpaid Services", and in the EEA,
   Switzerland and the UK only paid services may be used for programs offered to users. skyarch sends
   screenshots. The page should say so when a Gemini key is added: "Turn on billing at Google first".
4. **Which limit** of requests a run gets. A proposal: 200, then skyarch asks whether to go on.

## The question: may this agent have the key?

**Not built**, as no agent needs it.

For an agent that officially takes a key but no address. The model is shown, not hidden; choosing it asks
once: the agent can read the key; it is the same key the others use through skyarch; it can be taken back on
this page. Taking it back stops skyarch from giving it. An agent that read it may have kept it, so the
question also says to delete the key at the service.

Only the person can answer, not an agent that clicks:

- The Settings window only asks for it. The question is a card of the shell's, like an approval, which the
  agent's tools can't press.
- skyarchd takes the yes only from the running shell (`is_shell`: the process systemd runs as the shell's
  unit), as a click of the pointer, not while the screen is locked, and not just after an agent has
  moved the pointer. "Allow for this request" already works that way.
- There is no command and no other bus call for yes. Taking back needs no question and works from
  anywhere.
- Kept as agent + service + date, without the key. It ends when the key is replaced or the service
  removed.

## Plan

**What moves**

| Now in the shell's Agents & models | Then in Settings |
|---|---|
| New model: service, address, key, its models | API models |
| New model: find, download, import; start and stop | Local model |
| An agent's tab: install, sign in, default model and effort, usage | Agents |

The small model menu in a chat stays; its settings icon, "New agent" and "New model" open the Settings page.
*Set up skyarch* keeps its steps and uses the same widgets.

**What people have already**

- `models.json` keeps its place and form: its `servers` and `hosted` are the services and models that
  "API models" shows. Keys stay in the keyring under the same names. Nobody types a key again.
- The model and agent chosen stay chosen. Offering a service to more agents changes no default.
- Providers added to Codex by hand stay as they are, under "Servers only for Codex": they speak Responses, which a
  service of another address in API models isn't asked for. One at skyarch's own model server's address doesn't
  answer any more, and its row says to choose the model itself.
- Sign-ins made in Pi or OpenCode stay theirs. skyarch doesn't read those keys to share them.

**`skyarch models`** keeps all its commands and works on the same list: `add`, `server` and `key` are "API
models"; `search`, `pull`, `import` are "Local model". `use` sets skyarch's own agent, as now. Not built: saying in `list`
which agents each model works with, and `use --agent codex`.

**Steps**, each useful alone; 1 to 7 are done:

1. Close the local model server to web pages (above).
2. One table in `skyarch-models`: agent × protocol → works, or the reason in words. Page, chat menu and
   command all read it.
3. The gateway in Rust, with the tests of `spikes/shared-models/check.py`; first for Pi and OpenCode, which take
   everything.
4. "API models" and "Local model" in Settings.
5. Codex, then Claude Code with an Anthropic key, then Antigravity with Gemini (tested again with the
   version and Landlock rules skyarch uses).
6. "Agents" in Settings; the shell's window goes, everything that led there leads to Settings.
7. Gemini for skyarch's own agent.
8. Later: the network of its own; the question about the key, once an agent needs it.

## One short run for each

For the person, with real keys. Each costs a few requests. First, once:

1. Settings > API models > Add a service. Choose OpenAI, paste the key, press Add.
2. Press Models on its row and turn on one small model.
3. The same for Anthropic, and for Gemini after turning on billing at aistudio.google.com.

Then for each agent: open it in Settings > Agents, install it if it isn't, and choose the model named below at its row.
Open a new chat, choose the agent, and ask "Which window is in front? Answer in one sentence."

| Agent | Model to choose | Good if |
|---|---|---|
| skyarch | the Gemini one | it answers with the right window |
| Claude Code | the Anthropic one, with "Anthropic" behind its name | the same, and Anthropic's console shows the requests |
| Codex | the OpenAI one, with "OpenAI" behind its name | the same |
| Pi | the Gemini one | the same |
| OpenCode | the Anthropic one | the same |
| Antigravity | the Gemini one | the same, without having signed in to Google |

Last, press New key at one service, type a wrong one and ask again: the chat should say that the service refused the
key, at once. Put the right key back. Afterwards the service's own usage page should show only these few requests.

## Known gaps

- No real service, key or account was used in any test.
- llama-server wasn't on the Mac used for the tests, so Start, Stop and the agents with a local model were only tried against a
  stand-in or not at all. Its key and refusals were read in the source.
- Installed Antigravity on ARM: confined in a test, but sign-in and plan not tried.
- The process that holds a loaded local model listens on a port of its own, at random, without a key. Web pages are
  refused there; another program of this computer isn't.
- Names of models added before this appear once Models was opened for their service. OpenAI gives none.
- No list prices for Gemini, so skyarch's own agent shows tokens and no amount. No effort to choose for skyarch's
  own agent with Gemini, nor for Pi and OpenCode with any of the person's models.
- Attachments other than pictures with Gemini in skyarch's own agent weren't tried.
- The agents can still reach the internet beside the gateway, all but Antigravity.
- Test scripts that choose agents with `busctl` are refused now, as any program but the settings and the shell is.
- A service the person added before addresses were kept in the keyring is asked again once they confirm its address.
- The settings are known by their program's path, not by a unit of systemd's, and the keyring answers every program of
  the user's (docs/architecture.md, "Only the person changes these").
- What a service tells of its models was read in the makers' documents and tried with stand-ins that answer as those
  say, not with the services. OpenAI's list has names alone, so there nothing is hidden or suggested, and a model that
  can't chat shows only once it is asked.
- Codex can be told a model's window but not whether it sees pictures: that is only in a list of models it would take
  whole in place of its own (`model_catalog_json`).
