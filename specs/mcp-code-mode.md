# MCP code mode and a shorter tool list

The headless IDE round raised the MCP tool list from 20 tools (17.8 KB, v0.4.62) to 36
tools (34.2 KB, plus 1.9 KB of server instructions), about 9,000 tokens every agent pays
before its first question. On 2026-12-16 兴来大人 asked for shorter descriptions and for code
mode, with every tool still listed.

Code mode is the tool `run_code`: the agent sends a short JavaScript program that calls
CodeOS tools as `tools.<name>(args)`, and only what the program returns and logs goes back.
It is ported from GateOS's gateway code mode (ADR-0010): QuickJS through `rquickjs`, one
fresh runtime per run, on its own thread; each tool call crosses a channel to the MCP
thread, which runs it with its warm language servers.

## Requirements

- R-001: `tools/list` and the server instructions together take at most 20 KiB, and each
  tool's description (but `run_code`'s) at most 300 characters.
  - AC-001: Given the tool list, when it is serialized with the instructions, then it is at
    most 20 KiB, and the failure names the five biggest tools.
- R-002: `run_code {code}` runs `code` as the body of an async function; every listed tool
  is `await tools.<name>(args)` with the same arguments as a direct call. The result is JSON
  text with `tool_calls`, `result` (what the program returned), `logs` (console.log lines)
  and, when it failed, `error`; a failed run is an error result that keeps the logs and the
  calls made.
  - AC-002: Given a program that calls `deps` and `find` and returns parts of both, when it
    is sent as a tools/call through the MCP handler, then the reply has 2 tool calls and
    the returned values.
  - AC-003: Given a program that calls a tool twice and logs, then `result`, `tool_calls`
    and `logs` hold the return value, 2 and the logged line.
- R-003: In a program, a tool with a JSON form (the query tools, deps, code actions,
  structural edits, rename) gives that JSON, the same as `codeos <command> --json` without
  `ok`; other tools give their text. Direct calls still answer in text.
  - AC-004: Given a program that calls `deps`, then `imports` is a list of paths.
- R-004: A tool error, or a refusal such as safe_delete finding uses, is thrown in the
  program as an `Error` with the tool's message, and can be caught.
  - AC-005: Given a tool that fails, when the program catches it, then the program
    continues with the message; uncaught, the run fails with the message.
- R-005: Limits: 30 s of script time (time inside tool calls is not counted), 64 MiB heap,
  50 tool calls, 100 KiB of output, 64 KiB of code.
  - AC-006: Given `while (true) {}`, then the run stops with "stopped after N s of script
    time"; given a tool call that takes longer than the limit, then the run still finishes.
  - AC-007: Given a program that makes 60 tool calls, then 50 are made and the run fails
    with "at most".
  - AC-008: Given a program that returns 200 KiB, then no result is returned and the error
    names the output limit.
- R-006: A program cannot call `run_code`, and has no host access but `tools` and
  `console`: no fetch, require, timers, files or process.
  - AC-009: Given a program that calls `tools.run_code`, then the call is refused without
    reaching the tool side.
  - AC-010: Given a program that checks `fetch`, `require`, `setTimeout`, `std`, `os` and
    `process`, then each is undefined.
- R-007: `docs/agents.md`, the agent tutorial and the `codeos-code-intel` skill describe
  `run_code` with an example.
  - AC-011: Given those three files, then each names `run_code` and shows `tools.`.
