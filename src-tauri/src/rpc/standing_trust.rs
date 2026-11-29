//! Settings › Trust (`services::standing_trust`): every standing yes in one
//! list. Removing each goes through its own command; nothing is granted here.

use crate::services::standing_trust::{self, TrustOverview};

super::commands! {
    /// Phones trusted to act, sign-ins always allowed, auto-approve rules, connector access, the Lock box keys' rules, and trackers always allowed
    fn get_standing_trust(state) -> TrustOverview => standing_trust::overview(&state).await;
}
