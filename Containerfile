# The Python-Agent image: the loop, a musl binary, on the official
# Python image — the system interpreter the agent's source runs on,
# and the pip its requirements install with.
#
# The container proxy is NOT in this image. The host injects it at
# runtime, and it may not be up at all until a request comes — which
# is why the program touches nothing of the proxy's until the proxy
# calls it: the requirements' cache at `POST /register`, the
# continuation and the MCP session at `POST /run`.
#
# tar and gzip, which pack and unpack the cached packages, are the
# runner image's own: Debian ships both in every install.
#
# Build from THIS directory. The crate takes the Diverge SDK by git at
# a pinned commit, so the build needs the network and nothing beside
# this directory:
#
#     podman build -f Containerfile .
#
# The builder is an Alpine rust image: the musl toolchain is its
# default target, and a static musl binary runs on the Debian below
# without asking it for anything. Digests pinned from Docker Hub;
# bump deliberately.

# rust:1.98.0-alpine3.24.
FROM docker.io/library/rust:1.98.0-alpine3.24@sha256:a10e64dd139b7387337c7fbe8aca31b959b57b2fd4c8ae20a02cf1d6ea424dce AS build

# `ring` (rustls' crypto) compiles C; build-base is the whole musl C
# toolchain. git: the SDK is fetched from its repository.
RUN apk add --no-cache build-base git

WORKDIR /build

COPY Cargo.toml Cargo.lock ./
COPY src src

# --locked: the versions the lockfile beside the crate resolved.
RUN cargo build --release --locked

# python:3.13-slim-bookworm, by digest: CPython 3.13 with pip, on
# Debian bookworm, and nothing else. `python3` on the path is this
# interpreter, and it is the one the harness runs and pip installs
# into — the system python, by ruling; no venv is made.
FROM docker.io/library/python:3.13-slim-bookworm@sha256:ed86c82274b3c69b52fb5820f358f0bd7df0b603332063cb5c6e32bd220c3e6e

# Where registration writes the harness and the agent's source; made
# here so the write needs no directory of its own to fail on.
RUN mkdir -p /var/lib/diverge-python

# The script runs from here, and whatever it writes stays for the
# container's life.
WORKDIR /root

COPY --from=build /build/target/release/python-agent /usr/local/bin/python-agent

# The image's arguments schema and its description, read by the proxy.
COPY .diverge /.diverge

# The loop's own server, on the loopback: 8080, or whatever `PORT`
# names. Nothing is exposed — the proxy the host injects is the only
# thing that dials it, and it is beside it.

ENTRYPOINT ["/usr/local/bin/python-agent"]
