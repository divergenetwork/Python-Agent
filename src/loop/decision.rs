//! A structured decision's run: the script, asked one decision, until
//! it answers.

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

/// Run the script on one structured decision, and stream what it
/// produces. The rules:
///
/// 1. **The decision is said back first**, as one
///    `user_structured_decisions` chunk, before the script runs: the
///    decision is taken, and the caller answers on it.
/// 2. **A decision is not a conversation's turn.** The script's
///    `input` is this run's own turns and nothing else: empty at the
///    first, then what the script said and what its tools answered.
///    The chat history is not read, and nothing of this run is added
///    to it, so no [`Item::Rest`] is ever yielded.
/// 3. **The script may call tools before it answers**, over as many
///    turns as it takes, exactly as on a chat run: every call of a
///    turn at once, each answer yielded as it lands, then the script
///    again.
/// 4. **A turn that answers ends the run.** The answer is one
///    `structured_decisions_response` chunk, and the stream ends
///    after the turn that carries it.
/// 5. **A turn is checked whole before any of it is said.** The run
///    ends, with nothing of the turn yielded, where the turn:
///    - holds more than one answer: [`Error::Answers`];
///    - answers and calls a tool: [`Error::AnsweredAndCalled`];
///    - neither answers nor calls: [`Error::Unanswered`], since no
///      later turn would differ;
///    - holds an answer that does not fit the questions:
///      [`Error::Unfit`], see [`fits`].
/// 6. **No queue.** Nothing is enqueued onto a decision's run, so
///    there is no seam and no last look.
pub async fn decide(
    client: &Client,
    decision: Decision,
) -> Result<impl Stream<Item = Result<Item, Error>> + Send + Unpin + use<>, Error> {
    let peer = client.mcp_peer().await.map_err(Error::Connect)?.clone();

    Ok(Box::pin(async_stream::stream! {
        // Rule 1.
        yield Ok(Item::Chunk(AgenticLoopChunk::UserStructuredDecisions(UserStructuredDecisionsChunk {
            r#type: Default::default(),
            decision: decision.clone(),
            meta: None,
        })));

        // Rule 2.
        let mut items: Vec<ContinuationItem> = Vec::new();
        loop {
            let Turn { chunks, calls } = match turn(&peer, &items, Some(&decision)).await {
                Ok(turn) => turn,
                Err(error) => {
                    yield Err(error);
                    return;
                }
            };

            // Rule 5.
            let mut answers = chunks.iter().filter_map(|chunk| match chunk {
                AgenticLoopChunk::StructuredDecisionsResponse(chunk) => Some(&chunk.decisions),
                _ => None,
            });
            let answer = answers.next();
            let checked = match (answer, answers.next()) {
                (Some(_), Some(_)) => Err(Error::Answers),
                (Some(_), None) if !calls.is_empty() => Err(Error::AnsweredAndCalled),
                (Some(answer), None) => fits(&decision.questions, answer),
                (None, _) if calls.is_empty() => Err(Error::Unanswered),
                (None, _) => Ok(()),
            };
            if let Err(error) = checked {
                yield Err(error);
                return;
            }
            let answered = answer.is_some();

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
            // Rule 4.
            if answered {
                return;
            }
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
        }
    }))
}

/// Whether the answers fit the questions. Nothing else checks this:
/// the daemon keeps an answer as it is said. The rules:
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
fn fits(questions: &[Question], answers: &IndexMap<String, Answer>) -> Result<(), Error> {
    let unfit = |question: &str, reason: &'static str| Error::Unfit {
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
