# Lua for extensions: Luau's sandbox vs a restricted Lua 5.5

2026-12-20. The M0 spike on the extension language: Luau with its sandbox mode, as the architecture
plans, against a hand-restricted Lua 5.5, the Lua that Hyprland 0.57 links (`liblua.so.5.5`) and its
config is written in. Both through `mlua` 0.12.3, one state per extension so that memory limits
are per extension and nothing is shared. The spike is `spikes/lua-sandbox` (outside the workspace:
`mlua` builds Lua from C and C++ sources, which the workspace's aarch64 check can't cross-compile).

Setups:

- **Luau:** the safe standard libraries, then `Lua::sandbox(true)`: built-in tables read-only,
  globals per thread.
- **Lua 5.5:** only `table`, `string`, `math`, `utf8`, `coroutine` and the base library, then
  `dofile`, `loadfile`, `load`, `collectgarbage`, `print` and `string.dump` removed.

Limits in both: 16 MiB of memory, 100 ms of time (Luau's interrupt callback; Lua's count hook every
1000 instructions).

## What a script can reach

| Attempt | Luau | Lua 5.5 |
|---|---|---|
| run a command (`os.execute`) | blocked (no such function) | blocked (no `os`) |
| open a file (`io.open`) | blocked (no `io`) | blocked |
| load a module (`require`) | blocked | blocked |
| run a file (`dofile`) | blocked | blocked |
| load bytecode (`load(string.dump(f))`) | blocked | blocked |
| load native code (`package.loadlib`) | blocked | blocked |
| debug library | blocked (`debug.getinfo` absent) | blocked |
| compile source (`loadstring`) | **runs** | blocked |
| its own environment (`getfenv`) | runs | absent |
| memory in use (`collectgarbage("count")`) | runs | blocked |
| the clock (`os.clock`) | runs | blocked |
| change the string library | blocked: read-only | **runs** |
| change string methods through the string metatable | blocked: read-only | **runs** |
| replace its own global (`math = nil`) | runs | runs |

Both keep scripts away from files, processes, modules and native code. Luau leaves `loadstring`
(source only, in the same sandbox; nothing gained by it, but removing it keeps extensions statically
readable) and a few harmless functions. Lua 5.5's built-in tables can be changed, which matters only
if states were shared; with one state per extension a script can only break itself.

## Limits

| Script | Luau | Lua 5.5 |
|---|---|---|
| fill a table | memory error at 26 ms | memory error at 18 ms |
| one huge string (`string.rep('x', 1e9)`) | memory error, at once | memory error, at once |
| loop forever | time limit at 100 ms | time limit at 100 ms |
| recurse forever | stack overflow at 2 ms | memory error at 18 ms |
| build strings forever | time limit at 100 ms | time limit at 100 ms |

Every state stays usable after its script is stopped.

**The difference is work inside one C function.** A pattern that backtracks exponentially
(`string.find(("a"):rep(n), ("a*"):rep(n) .. "b")`) never returns to the interpreter loop:

| n | Luau | Lua 5.5 |
|---|---|---|
| 10 | 15 ms | 3 ms |
| 12 | stopped at 100 ms | 44 ms |
| 14 | stopped at 100 ms | 679 ms |
| 16 | stopped at 100 ms | **10.3 s** |

Lua's hook isn't called inside C functions, so the 100 ms limit doesn't hold: each step of two
multiplies the time by about 15, and one line of an extension could hold its thread for hours.
Luau's interrupt stops the same pattern at the limit. Getting that from Lua 5.5 would take patching
its string library or running each extension in a process of its own.

## Cost

| | Luau | Lua 5.5 |
|---|---|---|
| a new sandboxed state | 202 µs | 31 µs |
| its memory | 458 KiB | 17 KiB |
| a call from a script into Rust | 71 ns | 26 ns |

A Luau state is about 25 times larger. Fifty extensions would take about 23 MiB, or less with
several extensions per state (Luau's sandbox gives each thread its own globals over read-only
built-ins), at the price of one memory limit for all extensions in it.

## Syntax

| Code | Luau | Lua 5.5 |
|---|---|---|
| Hyprland-style calls (`hl.bind("SUPER + Q", { ... })`) | yes | yes |
| integer division `//` | yes | yes |
| bitwise operators (`&`, `\|`, `<<`) | no (`bit32`) | yes |
| integers (`math.type`) | no: numbers are doubles | yes |
| `goto` | no | yes |
| `<const>` | no | yes |
| `global` declarations (5.5) | no | yes |
| `+=`, `continue`, `if` expressions, string interpolation, type annotations | yes | no |

Real files, compiled in both: our `config/hypr/skyarch.lua` (42 lines), the VM's `hyprland.lua` (387
lines, Hyprland's example config with our changes), Hyprland's shipped example config (366 lines)
and its API stubs `hl.meta.lua` (2016 lines): **all compile as Luau unchanged.** Hyprland's config
style is the common subset: tables, functions, method calls, string keys. Someone who writes
Hyprland config can write skyarch extensions; only code that uses the Lua 5.3+ additions above won't
carry over.

## Decision

**Luau, as planned.** The time limit has to hold for any extension code, and only Luau's does. The
sandbox mode also makes the built-ins read-only without any wrapping of our own. What it costs (a
larger state, slower calls) doesn't matter at extension scale. Remove `loadstring` from the sandbox
environment when the extension host is built.
