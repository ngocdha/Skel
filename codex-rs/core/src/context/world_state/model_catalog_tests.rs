use super::super::test_support::FragmentSectionTestExt as _;
use super::*;
use pretty_assertions::assert_eq;

/// Saved sessions hold this hash. Another value would repeat the notice when they resume.
const EMPTY: &str = "ea1a55de2973a50e2e404222c5499c24df5591ed";

#[test]
fn only_an_earlier_listing_is_answered() {
    let empty = WorldStateHash(EMPTY.to_string());
    let listing = WorldStateHash("0".to_string());
    for (previous, notice) in [
        (PreviousSectionState::Absent, false),
        (PreviousSectionState::Known(&empty), false),
        (PreviousSectionState::Known(&listing), true),
        (PreviousSectionState::Unknown, true),
    ] {
        let (snapshot, fragment) = ModelCatalogState.render_fragment_diff(previous);
        assert_eq!(snapshot.as_ref(), Some(&empty));
        assert_eq!(
            fragment.map(|fragment| fragment.render()),
            notice.then(|| input_text(
                "<model_catalog>\nThe previous spawn_agent model catalog no longer applies.\n</model_catalog>"
            ))
        );
    }
}
