# unafk for agents

`unafk-agent` lets an AI agent see and use your computers through their unafk
hosts. It is an MCP server: an agent starts it and gets tools to take a
screenshot, click, type and press keys on the computers you allow.

It is a different thing from the assistant access in the Mac app
(`unafk-mac mcp`). That one acts through the app's window, on the one computer
you have on screen. This one has no window, holds several computers at once,
and runs on macOS, Linux and Windows, so an agent on a server can use it.

The hosts need no change. To a host, the agent is one more viewer from one of
your own devices.

## What it needs

- Tailscale, signed in, on the computer where the agent runs.
- `ffmpeg` on that computer. The host sends video; ffmpeg turns it into the
  pictures an agent reads.
- The unafk host on every computer the agent should use.

## Build

    cd agent
    go build -o unafk-agent .

## You decide what an agent may do

Nothing is allowed until you say so. Per computer, an agent may see the
screen, or see and control it:

    unafk-agent computers             # your computers and what agents may do
    unafk-agent allow studio see
    unafk-agent allow buildbox control
    unafk-agent deny studio

A computer that is off is never contacted, not even to ask whether the host
runs. Changes apply at once, also to a computer an agent has open.

To stop every agent now:

    unafk-agent stop
    unafk-agent resume

Each tool call is written to `agent-log.jsonl` next to the permission file
(`agent.json`, in your config folder under `unafk`), so you can read afterwards
what an agent did. Typed text is not kept, only its length.

The host's own controls still apply: pausing the host, or ending the session
at the computer, shuts an agent out like any other viewer.

Know the limits. These rules bind an agent that works through the tools. An
agent that can also run commands on the same computer could run
`unafk-agent allow` itself, or talk to a host directly, as any program on your
own devices can. If that matters, run the agent as a user that cannot write
the permission file, and do not give it a shell.

An agent's session takes the place of a viewer that is watching the same
screen, as a second app would. Its pointer and keys are the same ones a person
at the computer uses.

## Give it to an agent

Claude Code:

    claude mcp add unafk-agent -- /path/to/unafk-agent

Others take the same thing as JSON:

    {"mcpServers": {"unafk-agent": {"command": "/path/to/unafk-agent"}}}

## Tools

`computers`, `connect`, `disconnect`, `screenshot`, `click`, `move`, `drag`,
`scroll`, `type`, `key`. Every tool but the first two takes `computer`, which
can be left out while only one is open. Positions are pixels in the last
screenshot of that computer.

To try it without an agent:

    unafk-agent shot studio screen.jpg
