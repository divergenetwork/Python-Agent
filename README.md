# Python-Agent

An agent for [Diverge](https://github.com/divergenetwork/Diverge) with
no model. Its arguments carry Python source, and every turn runs that
source against the whole conversation. What the source answers is what
the agent says.

It began as a copy of the `python` agent in the Diverge repository.

## Making one

The agent's template arguments:

```json
{
  "python": "[{\"type\": \"assistant_text_content\", \"text\": \"hello\"}]",
  "requirements": {"requests": {"operator": "==", "version": "2.32.3"}},
  "dependencies": []
}
```

| member | what it is |
|---|---|
| `python` | The source, run as written on every turn. Required. |
| `requirements` | Packages the source needs, each a name with one version constraint. Installed with pip once, when the agent registers. Optional. |
| `dependencies` | Tool containers the agent depends on, each a Diverge dependency tool template. The daemon deploys them and serves their tools to the script. Optional. |

The full JSON Schema is in the image's document,
[`.diverge/DIVERGE.md`](.diverge/DIVERGE.md).

## What the script sees

Three names are defined before the source runs:

| name | holds |
|---|---|
| `input` | The conversation so far: every chunk said, and each user message as a list of MCP content blocks. This turn's message is last. |
| `tools` | The tools the agent is served, listed anew before every run of the script. |
| `resources` | The resources the agent is served, listed the same way. |

## What the script answers

A JSON array of chunks, given as the source's last expression or
printed. A value that is not `None` wins over what was printed.

The script may say the six assistant chunks (`assistant_reasoning`,
`assistant_text_content`, `assistant_image_content`,
`assistant_audio_content`, `assistant_tool_call`,
`assistant_refusal`) and `notification`. Any other chunk refuses the
whole answer.

To call a tool, the script says an `assistant_tool_call`. The agent
makes every call of the turn at once, and runs the script again with
the answers at the end of `input`. A turn that calls nothing ends the
run, unless a message arrived meanwhile.

The agent takes chat only. It makes no structured decisions.

[`HARNESS.md`](HARNESS.md) states the whole contract: how the source
is run, how a failure is reported, and what is kept between runs.

## Building

One Rust crate, with its `Containerfile` beside it. The build context
is this folder. Build it with Diverge itself:

```bash
diverge run images build '{"provider": <provider identity>,
  "containerfile": "<the text of Containerfile>",
  "context": {"volume": "<a volume holding this repository>", "path": []},
  "platforms": ["linux/amd64"]}'
# … {"built":{"digest":"sha256:…","bytes":…}}
```

The digest is what an agent template names as its image.

The crate takes the Diverge SDK by git at a pinned commit, so the
build needs the network.
