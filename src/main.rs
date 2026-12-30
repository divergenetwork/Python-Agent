//! The `python` agent, as a container.
//!
//! The program an agent container runs for a Python agent: an HTTP
//! server on the container's loopback, at the port the SDK's
//! [`diverge_sdk::container_proxy::inside::port()`] names, that the proxy beside it
//! forwards the provider's asks to. `POST /run` runs a loop — one at
//! a time, the lock held for exactly the stream's life, so a run
//! after the first resumes the conversation and a run beside it is
//! refused — and streams its chunks back as server-sent events;
//! `POST /enqueue` is the running loop's queue, answered at once;
//! `--schema`, the program's one argument, prints the JSON Schema of
//! the agent value this image accepts (see [`main`]); `POST
//! /register` is that value, told once for the container's life
//! before any loop — a run before it is refused — and is when its
//! source is written to disk. Its requirements are prepared behind
//! the registration's answer, from the image's cache of them where
//! it has them and from pip where it has not, and the first run
//! waits for them: see [`registration`] and [`packages`].
//! No model: every turn RUNS the agent's Python against the whole
//! conversation and the caller's tool and resource lists, and reads
//! what its last expression answers. Its tool calls go through the
//! proxy's MCP server; the history it resumes from, and leaves
//! behind, is one row in the compartment of the scope `instance`,
//! reached through the proxy's loopback pgwire.
//!
//! # Nothing of the proxy's before a request
//!
//! The proxy is not part of this image: the host injects it at
//! runtime, and it may not be up at all until a request comes. So
//! the server binds and waits, and the first thing to touch the
//! proxy — the database, the MCP session — is `POST /run` itself.
//! Registration itself touches the disk alone. The preparation it
//! starts reaches the compartment of the scope `image`, through the
//! proxy that has just called `/register` and so is up. Making
//! the [`Client`] is no I/O.
//!
//! # What is an error, and what is not
//!
//! Anything that fails before the loop has said a single thing is a
//! real error — a non-`2xx`, with a JSON reason, and no stream:
//! arguments that are not a Python agent, requirements that will
//! not install, a database that will not answer, a history that will
//! not open, an MCP session that will not connect — and the first
//! item of the loop itself, which is pulled before the response is
//! decided. That first item is the run's messages' user parts, said
//! before the script runs: `/run` answers once the messages are
//! taken, never after turn one. A failure AFTER output — the first
//! run of the script among them: raising, breaking the harness,
//! answering the wrong shape, saying a chunk it may not, calling a
//! tool that does not exist — is a fatal `notification` chunk, the
//! loop's own last word, then the stream's end. The stream never
//! carries an error of its own: it is chunks, and only chunks.

mod agent;
mod claim;
mod continuation;
mod history;
mod packages;
mod r#loop;
mod queue;
mod registration;
mod run;

use std::convert::Infallible;
use std::io::Write as _;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::sse::{Event, Sse};
use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::container_proxy::inside::agent::enqueue;
use diverge_sdk::container_proxy::inside::register;
use diverge_sdk::container_proxy::inside::agent::run as run_endpoint;
use diverge_sdk::provider::endpoints::containers::agents::run::server::response::{
    AgenticLoopChunk, NotificationChunk,
};
use futures_util::{Stream, StreamExt as _};
use serde_json::Value;

use crate::agent::Agent;
use crate::claim::Claim;
use crate::continuation::Continuation;
use crate::queue::{Closed, DECISIONS, QUEUE};
use crate::r#loop::Item;

/// A refusal: the status, and a JSON reason.
type Refusal = (StatusCode, Json<Value>);

/// The program: the server, or — on `--schema` — the schema.
///
/// The program takes one argument, `--schema`, and no other: exactly
/// that prints the JSON Schema of [`Agent`] on stdout and exits 0
/// ([`schema`]); no argument is the server, for the container's
/// life; anything else — another argument, or more than one — is a
/// usage line on stderr and exit 2. The image's ENTRYPOINT never
/// passes the argument. It exists so the image's `/.diverge/DIVERGE.md`,
/// whose frontmatter's `schema` is this schema and which the proxy reads for
/// what the `arguments` may be, is generated from the type the run
/// reads — `cargo run -- --schema`, by the assembler — and never
/// written by hand, so the file and the type cannot disagree.
fn main() {
    let mut arguments = std::env::args_os().skip(1);
    match (arguments.next(), arguments.next()) {
        (None, None) => {}
        (Some(argument), None) if argument == "--schema" => return schema(),
        _ => {
            usage();
            std::process::exit(2);
        }
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("the runtime could not be built");
    runtime.block_on(serve());
}

/// `--schema`: the JSON Schema of [`Agent`], pretty-printed on stdout
/// with a trailing newline.
///
/// This is the one thing the program ever writes to stdout, and
/// deliberately: stdout IS the answer, read whole by the assembler
/// that writes `/.diverge/DIVERGE.md`. Either failure is said on stderr and
/// the exit is 1 — never a partial or empty schema passed off as
/// the answer: serialising, which cannot fail (a [`schemars::Schema`]
/// is a JSON value already), and the write, which can, when the
/// reader closes the pipe early.
fn schema() {
    let text = match serde_json::to_string_pretty(&schemars::schema_for!(Agent)) {
        Ok(text) => text,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "{error}");
            std::process::exit(1);
        }
    };
    if let Err(error) = writeln!(std::io::stdout(), "{text}") {
        let _ = writeln!(std::io::stderr(), "{error}");
        std::process::exit(1);
    }
}

/// The usage line, on stderr, for arguments that are not the one.
fn usage() {
    let _ = writeln!(std::io::stderr(), "usage: python-agent [--schema]");
}

/// The server, for the container's life.
///
/// Bound on the loopback: the proxy is the only thing that dials it,
/// and the proxy is beside it.
async fn serve() {
    let app = axum::Router::new()
        .route("/register", axum::routing::post(register))
        .route("/run", axum::routing::post(run))
        .route("/enqueue", axum::routing::post(enqueue))
        // No limit here: the civilization's own, 64 MiB for each message, is
        // the only one, and the proxy joins those that wait into one request.
        .layer(axum::extract::DefaultBodyLimit::disable())
        .with_state(Arc::new(Client::new()));

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", diverge_sdk::container_proxy::inside::port()))
        .await
        .expect("the port could not be bound");
    axum::serve(listener, app)
        .await
        .expect("the server stopped unexpectedly");
}

/// `POST /run`: the loop, of a chat run or of a structured
/// decision's. A decision's run takes no history and no queue: see
/// [`r#loop::decide`]. What follows is the chat run's, and the claim,
/// the first item and the stream are both kinds'. A run of the
/// program's own is refused `400`: this agent never asks for one.
///
/// Prepares everything the loop needs, starts it, and pulls its FIRST
/// item before answering — the messages' user parts, said before the
/// script runs, so the answer comes once the messages are taken: an
/// error there is a real error, the status and the reason, with no
/// stream begun. Then the stream — the first
/// chunk, then every chunk as it comes, each history at rest saved as
/// it is reached, and a failure after the first chunk a fatal
/// notification.
///
/// A run before registration is refused (`409`) before anything
/// else. One run at a time: the [`Claim`] is taken next and refused
/// with `409` while another holds it, and it lives exactly as long
/// as the stream — released on every refusal below, and otherwise
/// captured into the stream, so it drops with it, finished or
/// abandoned. The queue is opened for this run right behind the
/// claim; every refusal before the loop exists closes it again, so an
/// `/enqueue` meant for a loop that will never look is refused `409`
/// `closed`, and the proxy keeps the batch for the next `/run`. Once
/// the loop exists its own guard closes the queue however the run
/// ends. The history comes from the cache when this container has
/// loaded or saved one, and from the row only the first time.
async fn run(
    State(client): State<Arc<Client>>,
    Json(request): Json<run_endpoint::request::Request>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    if !registration::registered() {
        return Err((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "kind": "unregistered",
                "error": "no agent has been registered",
            })),
        ));
    }
    // The agent's requirements, in place before anything is claimed:
    // waited for while they are prepared, however long that takes. A
    // failure is a real error, the status and the reason, and the
    // next run prepares again.
    if let Err(error) = registration::prepared(&client).await {
        return Err((error.status(), Json(error.message())));
    }
    // Not a refusal of the kind below: the running loop owns the
    // queue, and this ask changes nothing.
    let Some(claim) = Claim::take() else {
        return Err((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "kind": "busy",
                "error": "a run is in progress",
            })),
        ));
    };
    // A structured decision's run, or a chat run: what is prepared,
    // and which loop it is, is by that. The history is a chat run's
    // alone, so a decision's run opens no database and no queue. A
    // run of the program's own is refused: this agent never asks for
    // one.
    let messages = match request {
        run_endpoint::request::Request::Chat { messages } => messages,
        run_endpoint::request::Request::StructuredDecisions(decision) => {
            // The decisions' queue, opened for this run: further
            // decisions join it by `/enqueue`. The loop's guard closes
            // it however the run ends.
            let generation = DECISIONS.open().await;
            let items = match r#loop::decide(&client, decision, generation).await {
                Ok(items) => items,
                Err(error) => return Err((StatusCode::INTERNAL_SERVER_ERROR, Json(error.message()))),
            };
            return stream(claim, None, items.boxed()).await;
        }
        run_endpoint::request::Request::Autonomous => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "kind": "autonomous",
                    "error": "this agent never asks for a run of its own",
                })),
            ));
        }
    };
    let generation = QUEUE.open().await;

    let pool = match sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(&client.postgres_url(diverge_sdk::container_proxy::inside::Scope::Instance))
        .await
    {
        Ok(pool) => pool,
        Err(error) => {
            return Err(refuse(
                generation,
                StatusCode::INTERNAL_SERVER_ERROR,
                serde_json::json!({
                    "kind": "continuation",
                    "error": error.to_string(),
                }),
            )
            .await);
        }
    };
    let continuation = match history::cached().await {
        Some(continuation) => continuation,
        None => match Continuation::load(&pool).await {
            Ok(continuation) => {
                history::remember(continuation.clone()).await;
                continuation
            }
            Err(error) => {
                return Err(refuse(generation, StatusCode::INTERNAL_SERVER_ERROR, error.message()).await);
            }
        },
    };

    if messages.is_empty() || messages.iter().any(|message| message.content.is_empty()) {
        return Err(refuse(
            generation,
            StatusCode::BAD_REQUEST,
            serde_json::json!({
                "kind": "content",
                "error": "a message needs content",
            }),
        )
        .await);
    }

    let items = match r#loop::r#loop(&client, continuation, messages, generation).await {
        Ok(items) => items,
        Err(error) => {
            return Err(refuse(generation, StatusCode::INTERNAL_SERVER_ERROR, error.message()).await);
        }
    };
    stream(claim, Some(pool), items.boxed()).await
}

/// The loop's items as the answer to `/run`: the first item decides
/// the status, and the rest is the stream.
///
/// `pool` is where a chat run's history is saved; a decision's run
/// has none, and yields no history. Every chunk of the stream is the
/// script's own, or the loop's fatal last word where the run failed:
/// the program says nothing else.
async fn stream(
    claim: Claim,
    pool: Option<sqlx::PgPool>,
    mut items: futures_util::stream::BoxStream<'static, Result<Item, r#loop::Error>>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, Refusal> {
    // The first item decides. Pulled here, before the status is
    // chosen: an error is the status; a chunk is the stream's first
    // event; a rest is saved like any other; nothing at all is an
    // empty stream, the loop over before it spoke. The loop's own
    // guard has the queue from here on, whichever it is.
    let first = match items.next().await {
        None => None,
        Some(Ok(Item::Chunk(chunk))) => Some(chunk),
        Some(Ok(Item::Rest(history))) => {
            if let Err(error) = rest(pool.as_ref(), history).await {
                return Err((StatusCode::INTERNAL_SERVER_ERROR, Json(error.message())));
            }
            None
        }
        Some(Err(error)) => {
            return Err((StatusCode::INTERNAL_SERVER_ERROR, Json(error.message())));
        }
    };

    Ok(Sse::new(async_stream::stream! {
        // The lock lives here now: it drops when the stream does.
        let _claim = claim;
        let mut items = items;
        if let Some(chunk) = first {
            yield Ok(event(&chunk));
        }
        while let Some(item) = items.next().await {
            match item {
                Ok(Item::Chunk(chunk)) => {
                    yield Ok(event(&chunk));
                }
                Ok(Item::Rest(history)) => {
                    if let Err(error) = rest(pool.as_ref(), history).await {
                        yield Ok(event(&notification(error.message(), true)));
                        return;
                    }
                }
                Err(error) => {
                    yield Ok(event(&notification(error.message(), true)));
                    return;
                }
            }
        }
    }))
}

/// The history at rest, saved and remembered. A run with no `pool`
/// keeps no history, and yields none.
async fn rest(pool: Option<&sqlx::PgPool>, history: Continuation) -> Result<(), continuation::Error> {
    let Some(pool) = pool else {
        return Ok(());
    };
    history.save(pool).await?;
    history::remember(Some(history)).await;
    Ok(())
}

/// `POST /register`: the `arguments`, the agent, once, for the container's life —
/// written on the way in.
///
/// A value this image will not take is `400`; an agent already
/// registered is `409`, whatever the second carries — the agent
/// never changes; the disk failing is `500`. `204` is the agent held
/// and its source on disk. The answer does not wait for the agent's
/// requirements: they are prepared behind it, while the caller
/// deploys the agent's tools, and the first run waits for them — see
/// [`registration`].
async fn register(
    State(client): State<Arc<Client>>,
    Json(request): Json<register::request::Request>,
) -> Result<StatusCode, Refusal> {
    let agent: Agent = match serde_json::from_value(request.arguments) {
        Ok(agent) => agent,
        Err(error) => {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "kind": "agent",
                    "error": error.to_string(),
                })),
            ));
        }
    };
    match registration::register(agent, client).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(error) => Err((error.status(), Json(error.message()))),
    }
}

/// `POST /enqueue`: the proxy's batch, onto the running loop's
/// queue, answered at once.
///
/// Content the program will not take is `400`, checked before
/// anything is accepted. Otherwise the batch joins whatever already
/// waits, and the answer is `204`: the messages are the loop's,
/// taken at its next seam as ONE user turn — with anything else
/// waiting — each message's user parts under its own key, and the
/// `204` is their delivery. Nothing waits on the loop, and nothing
/// withdraws a message once accepted. A run whose last look has
/// closed the queue — or no run at all — is `409`
/// `{"kind":"closed"}`, nothing accepted: the proxy keeps the batch
/// and starts the next run on it.
///
/// A structured decision is the same, onto the decisions' queue: it
/// joins a run a decision started, taken at that run's next seam and
/// said back there. A chat run's decisions' queue is closed, and a
/// decision run's chat queue is, so the other kind is `409`
/// `{"kind":"closed"}` and waits at the proxy for the run's end.
async fn enqueue(Json(request): Json<enqueue::request::Request>) -> Result<StatusCode, Refusal> {
    let accepted = match request {
        enqueue::request::Request::Chat { messages } => {
            if messages.is_empty() || messages.iter().any(|message| message.content.is_empty()) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "kind": "content",
                        "error": "a message needs content",
                    })),
                ));
            }
            QUEUE.enqueue(messages).await
        }
        // A decision joins a run a decision started, as a chat
        // message joins a chat run: taken at the run's seams.
        enqueue::request::Request::StructuredDecisions(decision) => DECISIONS.enqueue(vec![decision]).await,
    };
    match accepted {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(Closed) => Err((
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "kind": "closed",
                "error": "the run has closed",
            })),
        )),
    }
}

/// A refusal before the loop exists: this run's queue closed, then
/// the status and the reason. The claim is the caller's local, and
/// drops on its return.
async fn refuse(generation: u64, status: StatusCode, message: Value) -> Refusal {
    QUEUE.close(generation).await;
    (status, Json(message))
}

/// One chunk, as the event that carries it: its JSON as the data.
///
/// Plain data never fails to serialize, so a chunk that does names a
/// bug rather than a circumstance; it goes out as a fatal
/// notification saying so, since the stream has no other way to
/// speak.
fn event(chunk: &AgenticLoopChunk) -> Event {
    match serde_json::to_string(chunk) {
        Ok(data) => Event::default().data(data),
        Err(error) => {
            let fatal = notification(
                serde_json::json!({
                    "kind": "chunk",
                    "error": format!("a chunk would not serialize: {error}"),
                }),
                true,
            );
            Event::default().data(serde_json::to_string(&fatal).unwrap_or_default())
        }
    }
}

/// A notification chunk, its fatality the caller's verdict.
fn notification(message: Value, is_fatal: bool) -> AgenticLoopChunk {
    AgenticLoopChunk::Notification(NotificationChunk {
        r#type: Default::default(),
        is_fatal,
        message,
        meta: None,
    })
}

#[cfg(test)]
mod tests {
    use diverge_sdk::shared::containers::info::Document;

    use super::*;

    /// The image's `.diverge/DIVERGE.md` is one Diverge accepts, and its
    /// schema is what `--schema` prints.
    #[test]
    fn the_document_agrees_with_the_program() {
        let document = Document::parse(include_str!("../.diverge/DIVERGE.md"), false).expect("the document is valid");
        let document = serde_json::to_value(&document).expect("the document is JSON");
        assert_eq!(document["type"], "agent");
        assert_eq!(document["schema"], serde_json::to_value(schemars::schema_for!(Agent)).expect("the schema is JSON"));
    }

    /// With no run, a decision finds its queue closed, `409`; a chat
    /// with no content is refused `400` before anything is accepted.
    #[tokio::test]
    async fn enqueue_routes_each_kind_to_its_queue() {
        let decision = serde_json::from_value(serde_json::json!({ "type": "structured_decisions", "key": "k", "content": [], "questions": [] })).expect("a decision");
        let (status, Json(said)) = enqueue(Json(decision)).await.expect_err("no run");
        assert_eq!((status, said["kind"].clone()), (StatusCode::CONFLICT, serde_json::json!("closed")));
        let chat = serde_json::from_value(serde_json::json!({ "type": "chat", "messages": [] })).expect("a chat");
        assert_eq!(enqueue(Json(chat)).await.expect_err("no content").0, StatusCode::BAD_REQUEST);
    }
}
