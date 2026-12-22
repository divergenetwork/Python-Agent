# The python harness — settled decisions

The operating rules for this container's implementation, accumulated
as they are settled. Each entry is a decision already made. Add to
this file as more is figured out. The execution contract below is
that of an earlier RustPython-in-wasm harness, carried to a real
interpreter; nothing here has been
run in the image, and the harness has been run only on a host
Python.

## What is built

The whole container, never run as an image: the agent vocabulary
with its schema (`agent/`); the server (`main.rs`, openrouter's);
openrouter's claim, queue, continuation and history verbatim;
registration (`registration.rs`), and the requirements' cache
behind it (`packages/`); the harness
(`harness.py`, carried in the binary and written to disk at
registration); one run of the script (`run/`); and the loop
(`loop/`): list, run, check, call, seam.

## The agent

`{python, requirements}`. `python` is the source, verbatim, never
trimmed. `requirements` is package → `{operator, version}`, ordered,
one constraint per package, PEP 440's seven operators (`===` is
out). Dropped from the SDK's reference type: `upstream` (the image
is the discriminator), `memory` and `disk` (the container request's
ceilings, not the agent's vocabulary).

## Registration answers, then the requirements are prepared

`POST /register` writes `/var/lib/diverge-python/harness.py` and
`agent.py`, holds the agent, and answers at once, declaring no tools,
so the caller deploys the tools the agent has while the requirements
are prepared. The disk failing is `500`; a second registration is `409`.
The handler runs under one lock.

The preparation starts on a task of its own as the registration
answers, and `/run` waits for it before it claims anything. Done
once for the container's life; one that failed is made again by the
next `/run`, which answers the failure if it fails again: `400
{kind: "requirements", error: {status, output}}` with everything pip
said, and `500` for the cache, the archive, the disk, or pip failing
to start.

## The requirements are cached, in the compartment of the scope `image`

Installed with `python3 -m pip install --user --no-cache-dir
--break-system-packages name<op>version…`, `PYTHONUSERBASE` being
`/var/lib/diverge-python/packages`. So everything pip writes for the
agent is beneath that one directory, and the script runs with the
same `PYTHONUSERBASE`, and with the directory's `bin` first on
`PATH`. System python still, and no venv: a user install is the
interpreter's own second place to look. `--break-system-packages`
holds on Debian's guarded interpreter and on the official image's
unguarded one alike.

The directory is kept whole, as a gzipped tar cut into 4 MiB rows,
in the compartment of the scope `image`, under the SHA-256 of the
requirements:
`name<op>version` lines, names normalized as PEP 503 does, sorted,
with the machine's architecture. Two tables, `requirements` (hash,
generation, updated) and `requirements_chunks`.

- Cached, and checked within 48 hours: unpacked. No lock. The read
  is one `REPEATABLE READ` transaction, so it sees one whole archive
  whatever is written meanwhile.
- Missing, or 48 hours past its last check: a session advisory lock
  on a number hashed from the key, on a connection of its own, then
  a second look. Fresh now: another container did the work; the
  lock is let go, then the set is unpacked. Still missing: pip
  installs into the emptied directory, and it is stored. Still
  stale: the set is unpacked, `pip install --upgrade
  --upgrade-strategy eager` is run, and `pip freeze --user --all`
  from before and after are compared. Equal: `updated` alone is
  written. Different: the directory is stored again, whole. pip
  refusing: the cached set is unpacked again and used, and `updated`
  is left.
- A store is one transaction: the new generation's rows, the row
  turned to it, the old generations deleted.
- A container that dies holding the lock lets go, since the lock is
  its connection's.
- The cache failing is the preparation failing. pip is not run in
  its place.

Never run: not the lock, not the tar pipes, not pip's user install
in this image.

## The run: `python3 harness.py agent.py`, once per turn

cwd `/root`, the image's environment, stdin one JSON object
`{input, tools, resources}`, stdout and stderr captured whole, no
timeout. The feed is written and the process waited for together;
the harness reads stdin to its end before it writes anything.

The harness: parse the source; if the last statement is a bare
expression, split it off, `exec` the rest and `eval` it; else `exec`
the whole. One globals dict, `__name__ == "__main__"`, with three
names the script did not define — `input`, `tools`, `resources`.
The script's prints go to a StringIO. The LAST line of the real
stdout is the envelope `{"eval": <value or null>, "stdout":
<captured>}`, then `flush` and `os._exit(0)` so nothing the script
left behind can print after it. No safeguards: rebinding `json`,
swapping `sys.stdout` back, or `sys.exit(0)` breaks the envelope,
and that is the author's problem. No base64 anywhere — the source
is a file and the input is stdin.

The exit classifies, in the CLI's order:

- nonzero status, or a signal → `exception {status, stderr}`, the
  traceback raw;
- clean exit, last non-empty line not an envelope → `harness {line,
  error}`;
- `eval` not `null` → the value; else the printed text, trimmed,
  read as JSON → `printed` if it is not JSON; nothing printed →
  `no_output`;
- the value not a list of chunks → `deserialize {path, error}`;
- a chunk the script may not say → `forbidden {index, chunk}`.

All under `{kind: "python", error: {…}}`.

## What the script may say

A JSON array of `AgenticLoopChunk`s, and only the six assistant
kinds — `assistant_reasoning`, `assistant_text_content`,
`assistant_image_content`, `assistant_audio_content`,
`assistant_tool_call`, `assistant_refusal` — plus `notification`.
Never `user` or `tool_response`: the delivered messages and the
tools' answers are the container's to say.
Nor `user_structured_decisions`, ever; nor
`structured_decisions_response` on a chat run, which has no decision
to answer. On a decision's run it is the answer: see below.
One forbidden chunk refuses the whole output. An empty array is a
turn that said nothing: no rest, and the queue's last look. The
script may return its chunks (last expression) or print them; the
return wins when it is anything but `None`.

## A structured decision's run

`/run` with a decision starts `loop/decision.rs`, not the chat loop.
The decision is said back first, one `user_structured_decisions`
chunk. The script is fed a fourth name, `decision` (`{key, content,
questions}`, the oldest decision not yet answered; `None` on a chat
run), and `input` is this run's own turns alone: empty, then the
script's chunks, its tools' answers, and each decision taken later.
No continuation is loaded or saved, no database is opened, and the
chat queue stays closed.

The decisions' queue is the chat queue's twin, opened for the run:
`/enqueue` with a decision joins it, and a decision is taken at the
chat run's seams — after a turn's tool answers, and after a turn that
calls nothing. Each decision taken is said back as its own
`user_structured_decisions` chunk, and joins `input` as that chunk.
After a call-less turn that leaves no decision unanswered, the look is
the last, atomic: empty is closed, and the run ends.

Each turn is checked whole before any of it is yielded; all under
`{kind: "loop", error: {…}}`:

- an answer with no `key` → `unkeyed`;
- an answer whose `key` is no decision waiting → `unknown_key {key}`;
- one decision answered twice → `answers {key}`;
- every decision left answered, and a tool called → `answered_and_called`;
- neither an answer nor a call, and no decision waiting in the queue →
  `unanswered`;
- an answer that does not fit → `unfit {key, question, error}`: every
  question answered and no other id; a noul with `{noul}`; a choice
  with one probability per option value; a score with one per level.
  The numbers themselves are not checked.

Tool calls go out as on a chat run. A turn may answer several
decisions, each by its key, in any order.

## No run of its own

The agent never asks for a run of its own, so `/run` with `{"type":
"autonomous"}` is refused `400 {kind: "autonomous", error}`.

## Nothing but the script speaks

Every chunk of a run is the script's own, the user parts or the
decision said back, a tool's answer, or the loop's one fatal
notification where the run failed. The program adds nothing else:
how the requirements were prepared is not reported in any run.

## What the script is fed

`input` is the history in its STORED form — the same untagged array
the continuation row holds: chunk objects, and each user message as
an array of MCP content blocks (text, image, audio, embedded
resource, resource link), this turn's message (or the delivered
messages) the last items, so a script that looks at `input[-1]` knows
which turn it is on. Nothing is converted for the script: what it
makes of an image is its own. `tools`
and `resources` are rmcp's `Tool`s and `Resource`s, RE-LISTED before
every invocation of the script — the first, and each one after a
turn's tool responses or a prompt taken at the turn's end. Nothing
is cached across turns.

## The calls: the last segment, in parallel, checked first

The last segment is everything after the most recent tool response;
since the script cannot say a tool response, the last segment is its
whole output. Every `assistant_tool_call` in it is a call,
fragments coalesced by id. Before anything of the turn is yielded,
every call's name is looked up in the very list the script was fed:
a name it does not carry is `{kind: "loop", error: {kind:
"unknown_tool", id, name}}` and ends the run — a real `500` on the
first turn, a fatal notification after. Then every call goes out at
once, each on its own task, BEFORE the turn's chunks are yielded, so
the calls run while the answer is read; each response is yielded and
recorded in completion order. Arguments that are not a JSON object
go as none; the tool's refusal is a tool response the script reads
next turn. A transport failure is fatal. No in-process reach back
into the container: the script calls
tools only by emitting chunks, and reads the answers on its next
run.

## The seams, the history, the queue

openrouter's, unchanged: after a turn's responses `QUEUE.take()`
delivers pending messages as `user` chunks and `Prompt` items, then
the history rests; a call-less turn that spoke rests first, then
`take_or_close()` — empty closes and ends the run, pending opens
another turn. The history keeps the assistant chunks with `_meta`
stripped and fragments coalesced, and the tool responses; not
notifications. One row, `continuation(id = 1, state jsonb)`.

## No timeouts

Nothing here times anything out: not pip, not the script, not a
tool call.
