//! Asks a model once more that was done without a word or a call. Small models do this in the middle
//! of a task, often after a thought, and the turn would end there with nothing said.

use codex_protocol::error::CodexErr;
use codex_protocol::error::CodexErrorDetails;
use codex_protocol::error::IncompleteKind;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::WarningEvent;

use crate::context::ContextualUserFragment;
use crate::context::EmptyAnswer;
use crate::session::session::Session;
use crate::session::turn_context::TurnContext;

/// The empty answers of one turn.
#[derive(Default)]
pub(super) struct EmptyAnswers {
    /// The newest answer was empty, and the model was asked once more.
    asked: bool,
}

impl EmptyAnswers {
    /// Notes an answer with words or a call, after which an empty one counts as the first again.
    pub(super) fn over(&mut self) {
        self.asked = false;
    }

    /// Whether the model is asked once more after an empty answer. It has been told why then, and so
    /// has the person. The second in a row ends the turn, and a plan pays for no request that
    /// nobody asked for.
    pub(super) async fn ask_again(&mut self, sess: &Session, turn: &TurnContext) -> bool {
        let provider = turn.provider.info();
        if self.asked || !provider.has_validated_route() || provider.uses_plan() {
            return false;
        }
        self.asked = true;
        let message = "the model gave no answer, so it was asked once more".to_owned();
        sess.send_event(turn, EventMsg::Warning(WarningEvent { message }))
            .await;
        sess.record_conversation_items(
            turn,
            &turn.capture_current_model_info(),
            &[ContextualUserFragment::into(EmptyAnswer)],
        )
        .await;
        true
    }
}

/// An empty answer that the decoder gives as an error, as it does on Chat. Nothing of it was saved.
pub(super) fn is_empty_answer(err: &CodexErr) -> bool {
    matches!(err.details(), CodexErrorDetails::ResponseIncomplete(cut) if cut.kind == IncompleteKind::Empty)
}
