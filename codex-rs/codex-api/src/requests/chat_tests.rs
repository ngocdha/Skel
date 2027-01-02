use super::*;
use pretty_assertions::assert_eq;
use serde_json::json;

fn shown(url: &str) -> ChatMessage {
    ChatMessage::User {
        content: ChatContent::Parts(vec![
            ChatPart::Text {
                text: "Look".into(),
            },
            ChatPart::picture(url.into()),
        ]),
    }
}

fn request(messages: Vec<ChatMessage>) -> ChatRequest {
    ChatRequest::streaming("m".into(), messages, vec![])
}

#[test]
fn the_cache_is_asked_for_at_the_top_of_a_request_and_only_where_it_is_set() {
    let plain = serde_json::to_value(request(vec![])).unwrap();
    let mut asking = request(vec![]);
    asking.server.cache_control = Some(crate::CacheControl::Ephemeral);
    let mut expected = plain.clone();
    expected["cache_control"] = json!({"type": "ephemeral"});
    assert_eq!(plain.get("cache_control"), None);
    assert_eq!(serde_json::to_value(asking).unwrap(), expected);
}

#[test]
fn text_stays_a_string_and_a_picture_is_a_part() {
    let said = ChatMessage::User {
        content: "Hi".to_owned().into(),
    };
    let request = request(vec![said, shown("data:a")]);
    assert_eq!(
        serde_json::to_value(&request.messages).unwrap(),
        json!([
            {"role":"user","content":"Hi"},
            {"role":"user","content":[
                {"type":"text","text":"Look"},
                {"type":"image_url","image_url":{"url":"data:a"}}
            ]}
        ])
    );
    assert_eq!(request.pictures(), (1, 6));
}

#[test]
fn the_oldest_pictures_make_room_for_the_later_ones() {
    let urls = |request: &ChatRequest| {
        let wire = serde_json::to_value(&request.messages).unwrap();
        let all = wire.as_array().unwrap().iter();
        all.map(|own| {
            own["content"][1]["image_url"]["url"]
                .as_str()
                .map(str::to_owned)
        })
        .collect::<Vec<_>>()
    };
    let all = || request(vec![shown("aaaa"), shown("bbbb"), shown("cccc")]);
    let kept = |own: &str| Some(own.to_owned());
    for (limit, left) in [
        (12, vec![kept("aaaa"), kept("bbbb"), kept("cccc")]),
        (11, vec![None, kept("bbbb"), kept("cccc")]),
        (8, vec![None, kept("bbbb"), kept("cccc")]),
        (4, vec![None, None, kept("cccc")]),
        (3, vec![None, None, None]),
    ] {
        let mut request = all();
        request.keep_pictures_within(limit);
        assert_eq!(urls(&request), left, "{limit}");
        assert!(request.pictures().1 <= limit);
        // The text beside it and the note in its place are there.
        let wire = serde_json::to_string(&request.messages).unwrap();
        assert_eq!(wire.matches("Look").count(), 3);
        assert_eq!(
            wire.matches("picture left out").count(),
            left.iter().filter(|own| own.is_none()).count()
        );
    }
}
