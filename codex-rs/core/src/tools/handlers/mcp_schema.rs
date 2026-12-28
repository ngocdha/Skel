//! The arguments of a server's tool, said in the words that Skel's own tools use, as far as that
//! goes: whatever serves a model takes those, and Skel can check a call against them.

use codex_tools::AdditionalProperties;
use codex_tools::JsonSchema;
use codex_tools::JsonSchemaPrimitiveType as Primitive;
use codex_tools::JsonSchemaType as Type;

/// Rewrites what many servers write for an argument that can be left out, which is a type or
/// `null`: it is that type, and left out. What more an object may hold is for the server to check.
pub(super) fn simplify(schema: &mut JsonSchema) {
    let is_null = |own: &JsonSchema| own.schema_type == Some(Type::Single(Primitive::Null));
    if let Some(Type::Multiple(types)) = &schema.schema_type
        && let [one, Primitive::Null] | [Primitive::Null, one] = types.as_ref()
    {
        schema.schema_type = Some(Type::Single(*one));
    }
    let choice = schema.any_of.as_deref().or(schema.one_of.as_deref());
    let choice = choice.filter(|ways| ways.len() == 2).unwrap_or_default();
    let ways: Vec<_> = choice.iter().filter(|own| !is_null(own)).collect();
    // The rest of the schema would hold beside the choice.
    let alone = schema.schema_type.is_none() && schema.enum_values.is_none();
    if alone && let [one] = ways[..] {
        let mut one = one.clone();
        one.description = schema.description.take().or(one.description);
        *schema = one;
    }
    if let Some(AdditionalProperties::Schema(_)) = schema.additional_properties {
        schema.additional_properties = Some(true.into());
    }
    let within = schema
        .properties
        .iter_mut()
        .flat_map(|own| own.values_mut());
    within.chain(schema.items.as_deref_mut()).for_each(simplify);
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use serde_json::Value;
    use serde_json::json;

    use super::*;

    fn simplified(schema: Value) -> Value {
        let mut schema: JsonSchema = serde_json::from_value(schema).unwrap();
        simplify(&mut schema);
        serde_json::to_value(schema).unwrap()
    }

    #[test]
    fn an_argument_that_can_be_left_out_has_its_own_type() {
        let text = json!({"type": "string", "description": "a page"});
        for nullable in [
            json!({"type": ["string", "null"], "description": "a page"}),
            json!({"anyOf": [{"type": "string"}, {"type": "null"}], "description": "a page"}),
            json!({"oneOf": [{"type": "null"}, {"type": "string", "description": "a page"}]}),
        ] {
            let whole = json!({
                "type": "object",
                "properties": {"a": nullable, "b": {"type": "array", "items": nullable}},
                "additionalProperties": false,
            });
            assert_eq!(
                simplified(whole),
                json!({
                    "type": "object",
                    "properties": {"a": text, "b": {"type": "array", "items": text}},
                    "additionalProperties": false,
                })
            );
        }
        let map = json!({"type": "object", "additionalProperties": {"type": "string"}});
        assert_eq!(
            simplified(map),
            json!({"type": "object", "additionalProperties": true})
        );
    }

    #[test]
    fn what_cannot_be_said_simply_stays() {
        for schema in [
            json!({"type": ["string", "integer"]}),
            json!({"type": ["string", "integer", "null"]}),
            json!({"anyOf": [{"type": "string"}, {"type": "integer"}]}),
            json!({"anyOf": [{"type": "null"}, {"type": "null"}]}),
            json!({"type": "string", "anyOf": [{"type": "string"}, {"type": "null"}]}),
            json!({"$ref": "#/$defs/a", "$defs": {"a": {"type": "string"}}}),
        ] {
            assert_eq!(simplified(schema.clone()), schema);
        }
    }
}
