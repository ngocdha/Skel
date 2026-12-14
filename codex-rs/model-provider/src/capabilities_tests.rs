use super::*;
use crate::create_model_provider;
use codex_model_provider_info::ModelProviderCapabilities;
use codex_model_provider_info::ValidatedRoute;
use pretty_assertions::assert_eq;

#[test]
fn capability_overrides_preserve_unspecified_provider_defaults() {
    for info in [
        ModelProviderInfo::default(),
        ModelProviderInfo::create_openai_provider(/*base_url*/ None),
        ModelProviderInfo {
            name: "Azure".to_string(),
            ..Default::default()
        },
    ] {
        let defaults = create_model_provider(info.clone(), /*auth_manager*/ None).capabilities();
        let provider = create_model_provider(
            ModelProviderInfo {
                capabilities: Some(ModelProviderCapabilities {
                    external_web_access: Some(false),
                    ..Default::default()
                }),
                ..info
            },
            /*auth_manager*/ None,
        );
        assert_eq!(
            provider.capabilities(),
            ProviderCapabilities {
                external_web_access: false,
                ..defaults
            },
        );
    }
}

#[test]
fn stateless_routes_cannot_inherit_hosted_capabilities() {
    for wire_api in [WireApi::Chat, WireApi::Responses] {
        let info = ModelProviderInfo {
            name: "Azure".into(),
            wire_api,
            capabilities: Some(ModelProviderCapabilities {
                validated_route: (wire_api == WireApi::Responses).then_some(ValidatedRoute::Device),
                external_web_access: Some(true),
                remote_compaction: Some(RemoteCompactionSupport::V2),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            create_model_provider(info, None).capabilities(),
            ProviderCapabilities {
                reasoning_summaries: wire_api == WireApi::Responses,
                image_generation: false,
                web_search: false,
                external_web_access: false,
                remote_compaction: RemoteCompactionSupport::Unsupported,
            }
        );
    }
}
