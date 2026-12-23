//! A structured decision's run: the script, asked its decisions, until
//! it has answered every one.

use diverge_sdk::container_proxy::inside::Client;
use diverge_sdk::provider::endpoints::containers::agents::run::server::response::{
    AgenticLoopChunk, ToolResponseChunk, UserStructuredDecisionsChunk,
};
use diverge_sdk::shared::containers::structured_decisions::{Answer, Decision, Question};
use futures_util::{Stream, StreamExt as _};
use indexmap::IndexMap;

use super::r#loop::{Turn, accumulate, dispatch, strip, turn};
use super::{Error, Item};
use crate::continuation::ContinuationItem;
use crate::queue::{CloseOnDrop, DECISIONS};

/// Run the script on structured decisions, and stream what it
/// produces. The rules:
///
/// 1. **Each decision is said back as it is taken**, as one
///    `user_structured_decisions` chunk: the one the run started on
///    before the script runs, and each one after at a seam (rule 6).
///    The decision is taken, and the caller answers on it.
/// 2. **Decisions are not a conversation's turns.** The script's
///    `input` is this run's own turns and nothing else: empty at the
///    first, then what the script said, what its tools answered, and
///    each decision taken after the first, as its
///    `user_structured_decisions` chunk. The chat history is not read,
///    and nothing of this run is added to it, so no [`Item::Rest`] is
///    ever yielded. The script's `decision` is the oldest decision
///    taken and not yet answered.
/// 3. **The script may call tools before it answers**, over as many
///    turns as it takes, exactly as on a chat run: every call of a
///    turn at once, each answer yielded as it lands, then the script
///    again.
/// 4. **An answer names its decision.** It is one
///    `structured_decisions_response` chunk whose `key` is the key of
///    a decision taken and not yet answered. A turn may answer several
///    decisions, each once, in any order.
/// 5. **A turn is checked whole before any of it is said.** The run
///    ends, with nothing of the turn yielded, where the turn:
///    - holds an answer with no `key`: [`Error::Unkeyed`];
///    - holds an answer whose `key` is no decision waiting:
///      [`Error::UnknownKey`];
///    - answers one decision twice: [`Error::Answers`];
///    - holds an answer that does not fit its decision's questions:
///      [`Error::Unfit`], see [`fits`];
///    - answers every decision left and calls a tool:
///      [`Error::AnsweredAndCalled`];
///    - neither answers nor calls, with no decision waiting in the
///      queue: [`Error::Unanswered`], since no later turn would
///      differ.
/// 6. **The seams are the chat run's.** After a turn's tool answers,
///    every decision waiting in [`DECISIONS`] is taken. After a turn
///    with no calls, the waiting decisions are taken where any is
///    still unanswered; where none is, the look is the last, atomic:
///    an empty queue is closed in the same lock hold that proved it
///    empty, and the stream ends.
///
/// `generation` is the run's number, from
/// [`DECISIONS.open`](crate::queue::Queue::open), quoted by the close.
pub async fn decide(
    client: &Client,
    decision: Decision,
    generation: u64,
) -> Result<impl Stream<Item = Result<Item, Error>> + Send + Unpin + use<>, Error> {
    // First, before anything can fail: the guard that closes the
    // queue however this run ends, as the chat run's does.
    let close = CloseOnDrop(&DECISIONS, generation);
    let peer = client.mcp_peer().await.map_err(Error::Connect)?.clone();

    Ok(Box::pin(async_stream::stream! {
        let _close = close;
        // Rule 1.
        yield Ok(Item::Chunk(said(&decision)));

        // Rule 2.
        let mut items: Vec<ContinuationItem> = Vec::new();
        let mut open: Vec<Decision> = vec![decision];
        loop {
            let Turn { chunks, calls } = match turn(&peer, &items, open.first()).await {
                Ok(turn) => turn,
                Err(error) => {
                    yield Err(error);
                    return;
                }
            };

            // Rules 4 and 5.
            let mut answered: Vec<String> = Vec::new();
            let mut checked = Ok(());
            for chunk in &chunks {
                let AgenticLoopChunk::StructuredDecisionsResponse(answer) = chunk else { continue };
                let Some(key) = answer.key.as_ref() else {
                    checked = Err(Error::Unkeyed);
                    break;
                };
                let Some(decision) = open.iter().find(|decision| &decision.key == key) else {
                    checked = Err(Error::UnknownKey { key: key.clone() });
                    break;
                };
                if answered.contains(key) {
                    checked = Err(Error::Answers { key: key.clone() });
                    break;
                }
                if let Err(error) = fits(key, &decision.questions, &answer.decisions) {
                    checked = Err(error);
                    break;
                }
                answered.push(key.clone());
            }
            if checked.is_ok() && answered.len() == open.len() && !calls.is_empty() {
                checked = Err(Error::AnsweredAndCalled);
            }
            // Rule 5's last: a turn that did nothing is no error only
            // where a decision is waiting to be taken.
            let mut taken = None;
            if checked.is_ok() && answered.is_empty() && calls.is_empty() {
                taken = DECISIONS.take().await;
                if taken.is_none() {
                    checked = Err(Error::Unanswered);
                }
            }
            if let Err(error) = checked {
                yield Err(error);
                return;
            }
            open.retain(|decision| !answered.contains(&decision.key));

            let mut kept: Vec<AgenticLoopChunk> = Vec::new();
            for chunk in &chunks {
                accumulate(&mut kept, chunk);
            }
            items.extend(kept.into_iter().map(ContinuationItem::Chunk));

            // Rule 3: the calls run while the turn is read.
            let mut pending = dispatch(&peer, calls);
            for chunk in chunks {
                yield Ok(Item::Chunk(chunk));
            }
            if pending.is_empty() {
                // Rule 6: the seam of a turn with no calls.
                if taken.is_none() {
                    taken = if open.is_empty() { DECISIONS.take_or_close().await } else { DECISIONS.take().await };
                    if taken.is_none() && open.is_empty() {
                        return;
                    }
                }
            } else {
                while let Some(joined) = pending.next().await {
                    let (id, result) = match joined {
                        Ok(answer) => answer,
                        Err(error) => {
                            yield Err(Error::Join(error));
                            return;
                        }
                    };
                    match result {
                        Ok(result) => {
                            let chunk = ToolResponseChunk {
                                r#type: Default::default(),
                                parent_tool_call_id: None,
                                id,
                                inner: result,
                            };
                            let mut kept = AgenticLoopChunk::ToolResponse(chunk.clone());
                            strip(&mut kept);
                            items.push(ContinuationItem::Chunk(kept));
                            yield Ok(Item::Chunk(AgenticLoopChunk::ToolResponse(chunk)));
                        }
                        Err(error) => {
                            yield Err(Error::CallTool(error));
                            return;
                        }
                    }
                }
                // Rule 6: the tool seam.
                taken = DECISIONS.take().await;
            }
            // Rules 1 and 2: each decision taken, said back and read.
            for decision in taken.into_iter().flatten() {
                let chunk = said(&decision);
                items.push(ContinuationItem::Chunk(chunk.clone()));
                yield Ok(Item::Chunk(chunk));
                open.push(decision);
            }
        }
    }))
}

/// A decision, said back: rule 1.
fn said(decision: &Decision) -> AgenticLoopChunk {
    AgenticLoopChunk::UserStructuredDecisions(UserStructuredDecisionsChunk {
        r#type: Default::default(),
        decision: decision.clone(),
        meta: None,
    })
}

/// Whether the answers fit the questions. Nothing else checks this:
/// the civilization keeps an answer as it is said. The rules:
///
/// 1. **Every question is answered, and nothing else is.** An answer
///    to no question of the decision's does not fit.
/// 2. **A `noul` is answered with a noul.**
/// 3. **A `choice` is answered with probabilities by option**: one
///    for every option's `value`, and for no other.
/// 4. **A `score` is answered with probabilities by level**: as many
///    as the question has levels.
///
/// What the probabilities are is the script's: nothing here holds
/// them to a range or to a sum.
fn fits(key: &str, questions: &[Question], answers: &IndexMap<String, Answer>) -> Result<(), Error> {
    let unfit = |question: &str, reason: &'static str| Error::Unfit {
        key: key.to_owned(),
        question: question.to_owned(),
        reason,
    };
    for question in questions {
        let id = question.id();
        let Some(answer) = answers.get(id) else {
            return Err(unfit(id, "the question is not answered"));
        };
        match (question, answer) {
            // Rule 2.
            (Question::Noul { .. }, Answer::Noul(_)) => {}
            // Rule 3.
            (Question::Choice { options, .. }, Answer::Choice(choice)) => {
                if choice.probabilities.len() != options.len()
                    || !options.iter().all(|option| choice.probabilities.contains_key(&option.value))
                {
                    return Err(unfit(id, "the probabilities are not one for each option"));
                }
            }
            // Rule 4.
            (Question::Score { levels, .. }, Answer::Score(score)) => {
                if score.probabilities.len() != levels.len() {
                    return Err(unfit(id, "the probabilities are not one for each level"));
                }
            }
            _ => return Err(unfit(id, "the answer is not of the question's type")),
        }
    }
    // Rule 1.
    if let Some(id) = answers.keys().find(|id| !questions.iter().any(|question| question.id() == id.as_str())) {
        return Err(unfit(id, "the decision has no such question"));
    }
    Ok(())
}
