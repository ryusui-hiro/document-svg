//! A person's review of a card: submit, approve, reject, and sign off the
//! safety holds. Every decision names the card digest it was given for, so
//! any change to the card's content leaves it unapproved again, and an
//! approval needs a validation of exactly that content that found it
//! current on its documents.

use serde::{Deserialize, Serialize};

use super::model::{ReviewEvent, ReviewState, SignOff, WorkCard};
use super::validate::{CardStatus, CardValidation};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewAction {
    /// Draft or rejected, to in review.
    Submit,
    /// In review, to approved; needs a current validation of this content.
    Approve,
    /// In review or approved, to rejected.
    Reject,
}

impl ReviewAction {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ReviewAction::Submit => "submit",
            ReviewAction::Approve => "approve",
            ReviewAction::Reject => "reject",
        }
    }
}

/// Who decided, when, and why.
#[derive(Clone, Debug, Default)]
pub struct Decision {
    pub by: String,
    pub at: Option<String>,
    pub note: Option<String>,
}

/// Applies one review action.
///
/// # Errors
///
/// When nobody is named, the card is not in a state the action applies to,
/// or an approval lacks a current validation of this content.
pub fn review(
    card: &mut WorkCard,
    action: ReviewAction,
    decision: &Decision,
    validation: Option<&CardValidation>,
) -> Result<(), String> {
    if decision.by.trim().is_empty() {
        return Err("invalid_argument: say who decides".into());
    }
    let digest = card.digest();
    // An approval of other content does not hold: the card is back in
    // review whatever its stored status says.
    let state = if card.review.status == ReviewState::Approved && !card.approved() {
        ReviewState::InReview
    } else {
        card.review.status
    };
    let next = match (action, state) {
        (ReviewAction::Submit, ReviewState::Draft | ReviewState::Rejected) => ReviewState::InReview,
        (ReviewAction::Approve, ReviewState::InReview) => {
            let Some(validation) = validation else {
                return Err(
                    "not_validated: approve with a validation of this content against its documents"
                        .into(),
                );
            };
            if validation.digest.as_deref() != Some(digest.as_str()) {
                return Err(
                    "not_validated: the validation given is of other content than this card".into(),
                );
            }
            if validation.status != CardStatus::Current {
                return Err(format!(
                    "not_current: the card is {} on its documents; {}",
                    validation.status.name(),
                    validation.reasons.first().cloned().unwrap_or_default()
                ));
            }
            ReviewState::Approved
        }
        (ReviewAction::Reject, ReviewState::InReview | ReviewState::Approved) => {
            ReviewState::Rejected
        }
        (action, state) => {
            return Err(format!(
                "invalid_state: {} does not apply to a card that is {}",
                action.name(),
                state.name()
            ));
        }
    };
    card.review.status = next;
    card.review.approved_digest = (next == ReviewState::Approved).then(|| digest.clone());
    card.review.history.push(ReviewEvent {
        action: action.name().into(),
        by: decision.by.clone(),
        at: decision.at.clone(),
        note: decision.note.clone(),
        card_digest: digest,
    });
    Ok(())
}

/// Signs the approved card off for `role`, releasing the holds that role
/// may release (all of them, or those named in `holds`).
///
/// # Errors
///
/// When the card is not approved for this content, a hold named is not on
/// the card or not the role's to release, or the role releases nothing.
pub fn sign_off(
    card: &mut WorkCard,
    role: &str,
    decision: &Decision,
    holds: &[String],
) -> Result<Vec<String>, String> {
    if decision.by.trim().is_empty() {
        return Err("invalid_argument: say who signs".into());
    }
    if !card.approved() {
        return Err("not_approved: only a card approved for this content is signed off".into());
    }
    for hold in holds {
        match card.safety_holds.iter().find(|item| item.hold_id == *hold) {
            None => return Err(format!("invalid_argument: the card has no hold {hold}")),
            Some(item) if item.release_role != role => {
                return Err(format!(
                    "not_permitted: {hold} is released by {}, not {role}",
                    item.release_role
                ));
            }
            Some(_) => {}
        }
    }
    let released: Vec<String> = card
        .safety_holds
        .iter()
        .filter(|hold| hold.release_role == role)
        .filter(|hold| holds.is_empty() || holds.contains(&hold.hold_id))
        .map(|hold| hold.hold_id.clone())
        .collect();
    if released.is_empty() {
        return Err(format!(
            "invalid_argument: {role} releases no hold of this card"
        ));
    }
    let digest = card.digest();
    card.sign_off.push(SignOff {
        role: role.into(),
        by: decision.by.clone(),
        at: decision.at.clone(),
        card_digest: digest.clone(),
        released_holds: released.clone(),
    });
    card.review.history.push(ReviewEvent {
        action: "sign_off".into(),
        by: decision.by.clone(),
        at: decision.at.clone(),
        note: decision.note.clone(),
        card_digest: digest,
    });
    Ok(released)
}
