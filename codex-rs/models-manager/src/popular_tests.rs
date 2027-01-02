use std::collections::HashSet;

use codex_protocol::openai_models::ModelInfo;
use pretty_assertions::assert_eq;

use super::*;
use crate::model_info::model_info_from_slug;

fn limits(slug: &str) -> Option<(Option<i64>, Option<i64>, bool)> {
    find(slug).map(|found| {
        (
            found.context_window,
            found.max_context_window,
            found.input_modalities.contains(&InputModality::Image),
        )
    })
}

/// The file changes whenever it is regenerated, so this checks its rules and
/// not its numbers.
#[test]
fn every_popular_model_loads_with_a_reason_and_usable_limits() {
    let entries: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../popular-models.json")).expect("popular-models.json");
    assert!(!entries.is_empty());
    assert_eq!(MODELS.len(), entries.len());
    let checked = crate::bundled_models_response()
        .expect("bundled catalog")
        .models;
    let mut seen = HashSet::new();
    for (entry, model) in entries.iter().zip(MODELS.iter()) {
        let name = &model.name;
        let reason = entry["reason"].as_str().expect("reason");
        assert!(reason.starts_with("No. "), "{name}: {reason}");
        assert!(!model.names.is_empty(), "{name}");
        assert!(
            0 < model.window && model.window <= model.max_window,
            "{name}"
        );
        for slug in &model.names {
            assert!(seen.insert(slug), "{slug} is listed twice");
            // models.json is searched first and would hide this entry.
            assert!(
                !checked.iter().any(|entry| slug.starts_with(&entry.slug)),
                "{slug}"
            );
            let found = find(slug).expect("listed model");
            assert_eq!(found.origin, ModelOrigin::Bundled);
            let mut unknown = model_info_from_slug(slug);
            unknown.context_window = Some(model.window);
            unknown.max_context_window = Some(model.max_window);
            unknown.display_name = name.clone();
            if !model.images {
                unknown.input_modalities = vec![InputModality::Text];
            }
            assert_eq!(ModelInfo::clone(&found.model), unknown);
        }
    }
}

#[test]
fn popular_models_match_whole_names_and_router_variants() {
    assert_eq!(
        limits("moonshotai/kimi-k3.2-flash"),
        Some((Some(1_048_576), Some(1_048_576), true))
    );
    let listed = limits("openai/gpt-oss-120b");
    assert!(listed.is_some());
    assert_eq!(limits("openai/gpt-oss-120b:free"), listed);
    for slug in [
        "openai/gpt-oss-120b-tuned",
        "openai/gpt-oss",
        "other/openai/gpt-oss-120b",
        // Without a namespace a colon can name the model's size.
        "gpt-oss:120b",
        "",
    ] {
        assert_eq!(limits(slug), None, "{slug}");
    }
}
