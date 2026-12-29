---
{
  "type": "agent",
  "name": "Python-Agent",
  "description": "An agent that runs Python source given in its arguments on every turn, with no model.",
  "schema": {
    "$schema": "https://json-schema.org/draft/2020-12/schema",
    "title": "Agent",
    "description": "An agent that runs Python instead of calling a model.\n\nNo `model` field, which is the point: nothing is sampled, so there\nis nothing to name — and no sampling parameters either. A Python\nagent occupies the same slot as a model-backed one and answers\ndeterministically, or as deterministically as its source does.\n\n# Credentials\n\nNone: there is no model, so no credential, and the script is\nhanded nothing but the conversation and the caller's lists.",
    "type": "object",
    "properties": {
      "python": {
        "description": "The source, verbatim.\n\nNever normalized — whitespace is significant in Python, so the\ntrimming applied to most string fields would change what the\ncode means. Written to disk as it is at registration, and run\nas it is every turn.",
        "type": "string"
      },
      "requirements": {
        "description": "Third-party packages the source needs: distribution name to\nversion constraint. Installed at registration, once.\n\nPrecision is the author's statement of intent: a loose\nspecifier says \"track updates\", an exact one says \"freeze\nthis\". A map rather than a list of requirement lines, so one\npackage cannot appear twice with constraints that contradict\neach other. Ordered, so the same set always serializes — and\ninstalls — identically instead of shuffling between runs.\n\nOne constraint per package, which is what the shape costs. A\ncompound range (`>= 2, < 3`) and an environment marker\n(`; python_version < \"3.11\"`) are both unrepresentable — the\nfirst needs two constraints for one name, the second needs a\nplace to put the marker. Both are legal in a\n`requirements.txt` and neither survives here.",
        "type": "object",
        "additionalProperties": {
          "$ref": "#/$defs/Version"
        }
      }
    },
    "required": [
      "python"
    ],
    "$defs": {
      "Version": {
        "description": "A constraint on which version of a package satisfies a\nrequirement.\n\nSplit into an operator and a version rather than kept as one\nstring, so the operator is a closed set a consumer matches on\ninstead of a prefix it has to parse off the front. `\">==2.0\"` is\nnot representable.\n\nThere is no \"any version\" — an operator is always required. Say\n`>= 0` and mean it, rather than leaving a consumer to decide what\nan absent constraint implies.",
        "type": "object",
        "properties": {
          "operator": {
            "description": "How to compare.",
            "$ref": "#/$defs/Operator"
          },
          "version": {
            "description": "What to compare against — a PEP 440 version, without the\noperator. `\"2.31.0\"`, not `\">=2.31.0\"`.\n\nLeft a string rather than parsed into components: PEP 440\nversions carry epochs, pre/post/dev segments and local\nidentifiers (`1!2.0.0rc1.post2+ubuntu.1`), and a structure that\nmodelled all of it would be a version parser in a wire type.",
            "type": "string"
          }
        },
        "required": [
          "operator",
          "version"
        ]
      },
      "Operator": {
        "description": "How a [`Version`](super::Version) compares, as PEP 440 defines\nthem.\n\nA closed set, so it is an enum rather than a string: an operator\npip does not understand fails to deserialize instead of failing\nat install time.\n\nSeven of PEP 440's eight. `===`, arbitrary equality, is omitted —\nit exists for versions that are not PEP 440 versions, and PyPI\nenforces PEP 440 on upload, so nothing reachable from the default\nindex can need it.",
        "oneOf": [
          {
            "description": "`==` — this version. The default, because freezing is the\nsafer thing to do by accident.",
            "type": "string",
            "const": "=="
          },
          {
            "description": "`!=` — anything but this version.",
            "type": "string",
            "const": "!="
          },
          {
            "description": "`>=` — this version or newer. The usual way to say \"track\nupdates\".",
            "type": "string",
            "const": ">="
          },
          {
            "description": "`>` — strictly newer.",
            "type": "string",
            "const": ">"
          },
          {
            "description": "`<=` — this version or older.",
            "type": "string",
            "const": "<="
          },
          {
            "description": "`<` — strictly older.",
            "type": "string",
            "const": "<"
          },
          {
            "description": "`~=` — compatible release. Newer, but not past the last\ncomponent: `~= 2.31.0` allows `2.31.4` and refuses `2.32.0`.",
            "type": "string",
            "const": "~="
          }
        ]
      }
    }
  },
  "memory": 268435456,
  "disk": 1073741824,
  "mode": "lazy",
  "chat": {
    "prompt_modalities": {
      "image": true,
      "audio": true,
      "file": true
    }
  },
  "structured_decisions": {
    "prompt_modalities": {
      "image": true,
      "audio": true,
      "file": true
    },
    "instruction_modalities": {
      "image": true,
      "audio": true,
      "file": true
    },
    "choice_modalities": {
      "image": true,
      "audio": true,
      "file": true
    }
  }
}
---
# Python-Agent

An agent that runs a Python script of yours in place of a model. Every turn runs the script against the whole
conversation, and what the script answers is what the agent says. It takes chat messages and structured
decisions.

## Setting it up

Make an agent template, and an agent from it:

```json
{
  "type": "agent",
  "image": {"digest": "sha256:<this image's digest>",
            "references": [{"registry": "registry.diverge.network", "name": "diverge/python-agent"}]},
  "extra_memory": 0,
  "extra_disk": 0,
  "arguments": {
    "python": "said = [block[\"text\"] for block in input[-1] if block[\"type\"] == \"text\"]\n[{\"type\": \"assistant_text_content\", \"text\": \"You said: \" + \" \".join(said)}]",
    "requirements": {"requests": {"operator": "==", "version": "2.32.3"}}
  },
  "authorizer": "none",
  "tools": []
}
```

- **`python`**, required: the script, exactly as it should run.
- **`requirements`**: the packages it needs, each with one version constraint: `==`, `!=`, `>=`, `>`, `<=`, `<` or
  `~=`. Leave it out if it needs none.
- **`authorizer`** is `"none"`: the agent asks the civilization for nothing.
- **`tools`**: it needs none. List the tool templates your script is to call, or attach the tools later.
- **`extra_memory`** and **`extra_disk`**: give it more where your script or its packages need it.

It needs no credential. The script is part of the template, so changing it means another template and another
agent.

## What the script sees

| name | what it holds |
|---|---|
| `input` | the conversation so far, a list. Each message sent to the agent is a list of content blocks; everything the agent said, and each tool's answer, is an object. What the agent was just told is last |
| `tools` | the tools the agent has now, each with its `name` and `inputSchema` |
| `resources` | the resources those tools offer |
| `decision` | the structured decision to answer, or `None` when it is a chat |

## What the script answers

A list of objects, as the script's last expression, or printed as JSON:

- **To say something**: `{"type": "assistant_text_content", "text": "…"}`. Images, audio, reasoning and refusals can
  be said too.
- **To call a tool**: `{"type": "assistant_tool_call", "id": "<any id>", "name": "<the tool's name>", "arguments": "<its
  input, as a JSON string>"}`. The script then runs again, with the tool's answer at the end of `input`.
- **To answer a decision**: `{"type": "structured_decisions_response", "key": decision["key"], "decisions": {…}}`, with
  one answer for each question, by its id:

| question | answer |
|---|---|
| `noul` | `{"noul": 0.25}` |
| `choice` | `{"probabilities": {"red": 0.7, "blue": 0.3}}`, one for each option's `value` |
| `score` | `{"probabilities": [0.1, 0.2, 0.7]}`, one for each level, in order |

The agent is done when the script calls no tool. An empty list says nothing. A decision must be answered by then.

## What it is allowed to do

Nothing on your civilization but use the tools it has. The script itself is ordinary Python: it can reach the
internet, and use the files of its own container.

## What it keeps

- **The conversation**, for as long as the agent exists. Decisions are not part of it.
- **The packages**, shared by every agent of this image that asks for the same ones. They are checked for updates
  every 48 hours.
- **Nothing else.** The script starts afresh each turn, and files it writes are lost when the agent stops.

## If it does not work

| what you see | why, and what to do |
|---|---|
| a `python` error with `exception` | the script failed: the error has Python's own message |
| `deserialize`, `printed` or `no_output` | the script did not answer a list as above |
| `forbidden` | the script said something only others say, a message or a tool's answer |
| `unknown_tool` | the agent has no tool of that name: look in `tools` |
| `requirements` | the packages could not be installed: the error has what `pip` said. The next message tries again |

Nothing stops a script that never ends: give it a limit of its own.

Source: [github.com/divergenetwork/Python-Agent](https://github.com/divergenetwork/Python-Agent).
