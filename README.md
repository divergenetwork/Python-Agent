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
  "requirements": {"requests": {"operator": "==", "version": "2.32.3"}}
}
```

| member | what it is |
|---|---|
| `python` | The source, run as written on every turn. Required. |
| `requirements` | Packages the source needs, each a name with one version constraint. Installed with pip once for every agent that lists the same ones, and cached: see "Requirements" below. Optional. |

The full JSON Schema is in the image's document,
[`.diverge/DIVERGE.md`](.diverge/DIVERGE.md).

The arguments name no tools, and the agent declares none. It is given
a tool on the civilization, by listing the tool's template on the agent's
record:

```bash
diverge run agents edit '{"agent":{"name":"<agent>"},"patch":[{"op":"add","path":"/tools/<tool template id>","value":{}}]}'
```

## What the script sees

Four names are defined before the source runs:

| name | holds |
|---|---|
| `input` | The conversation so far: every chunk said, and each user message as a list of MCP content blocks. This turn's message is last. |
| `tools` | The tools the agent is served, listed anew before every run of the script. |
| `resources` | The resources the agent is served, listed the same way. |
| `decision` | On a decision's run, the oldest decision not yet answered; `None` on a chat run. See "Structured decisions" below. |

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

## Structured decisions

The agent takes structured decisions as well as chat. On a decision's
run:

- `decision` holds the oldest decision not yet answered: its `key`,
  its `content` and its `questions`. On a chat run it is `None`, which
  is how a script tells the two apart.
- `input` holds only that run's own turns: empty at first, then what
  the script said and what its tools answered. A decision is not part
  of the conversation, and the chat history is neither read nor
  changed.
- More decisions can arrive while the run is going, as chat messages
  do on a chat run. Each joins `input` as a `user_structured_decisions`
  chunk, carrying its `key`, `content` and `questions`, after the
  turn's tool answers or after a turn that calls nothing.
- The script answers a decision by saying one
  `structured_decisions_response` chunk with the decision's `key`, and
  an answer for every question by its id. One turn may answer several
  decisions, in any order:

  ```json
  {"type": "structured_decisions_response", "key": "<the decision's key>", "decisions": {
    "q1": {"noul": 0.25},
    "q2": {"probabilities": {"red": 0.7, "blue": 0.3}},
    "q3": {"probabilities": [0.1, 0.2, 0.7]}
  }}
  ```

  A `noul` is answered with a number, a `choice` with one probability
  for each option's `value`, and a `score` with one probability for
  each level, in order.
- The script may call tools first, over several turns. The run ends
  once every decision is answered and no other is waiting.

The run ends with a fatal notification when a turn gives an answer
with no `key` or with a key that is no decision waiting, answers a
decision twice, gives an answer that does not fit the questions,
answers every decision left and calls a tool at once, or neither
answers nor calls a tool while no new decision is waiting.

[`HARNESS.md`](HARNESS.md) states the whole contract: how the source
is run, how a failure is reported, and what is kept between runs.

## Requirements

Installing packages is the slow part of starting an agent, and it is
all network. One template may have a hundred agents with the same
requirements, so what pip installs is kept and shared.

The cache is in the compartment of the scope `image`, the Postgres
database every container of this image reaches. A set of
requirements is kept under a hash of the requirements themselves,
sorted, so the order they are listed in does not matter.

When an agent starts:

| the cache has | the agent does |
|---|---|
| The set, checked for updates in the last 48 hours | Unpacks it. Nothing is downloaded. |
| Nothing | Takes the set's lock, installs with pip, and stores the result. |
| The set, not checked for 48 hours or more | Takes the set's lock and asks pip for updates. If nothing changed, only the time is written. If something did, the result is stored again. |

Only one agent holds a set's lock at a time. An agent that gets the
lock looks again first: if another agent did the work while it
waited, it lets go and unpacks what that agent stored. Unpacking
takes no lock, so any number of agents unpack at once.

If pip cannot reach the network when it checks for updates, the
cached set is used as it is, and the next agent to start checks
again.

The agent registers before any of this is done, so the tools it
has are deployed while its packages are prepared. Its first
run waits for the packages. If the preparation fails, that run is
answered with the reason, and the next run tries again.

Packages are installed for the agent alone, under
`/var/lib/diverge-python/packages`, and not into the system
interpreter.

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

The crate takes the Diverge SDK from crates.io, so the build needs
the network.

## Releasing

The image is published at [`registry.diverge.network/diverge/python-agent`](https://diverge.network/registry/diverge/python-agent),
built for `linux/amd64` and `linux/arm64`.

A release is run by hand: on GitHub, under Actions, choose the
[release workflow](.github/workflows/release.yml) and press "Run
workflow". The version released is the `version` in `Cargo.toml`, so to
release a new one, change it there and commit first.

The release also tells the registry which version of Diverge the image
is built for: the version of the `diverge-sdk` dependency in
`Cargo.toml`. The dependency must name one version, as `"1.0.4"` or
`{ version = "1.0.4" }` do: a range, or a `git` or `path` dependency
with no version, stops the run before the build.

What a run does:

1. Reads the version, and checks that this repository may publish
   before anything is built.
2. Builds each platform on a runner of that platform, and pushes each
   by its digest, with no tag.
3. Once both are pushed, joins them into one image and tags it with
   the version and `latest`.

A version released again takes its tag: the tag then names the new
image, and the old one is still there by its digest.

No secret is stored in this repository. The registry repository lists
this GitHub repository as a trusted publisher, so each job proves to
`identity.diverge.network` which repository it runs in, and is given a
token for the registry that lasts an hour.

The run's summary states the image's digest, which is what an agent
template names.

## License

[MIT](LICENSE), © Objective Artificial Intelligence, Inc.
