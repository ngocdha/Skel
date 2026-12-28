//! Settings for the JSON schemas that Codex publishes or shows a model.
//!
//! They keep the shape that schemars 0.8 gave these schemas, on which clients and model-facing tool
//! definitions rely.

use schemars::Schema;
use schemars::generate::SchemaSettings;
use schemars::transform::Transform;
use schemars::transform::transform_subschemas;
use serde_json::Value;

/// Marks a schema of which [`KeepShape`] and [`RemoveOptionalNulls`] leave the `const` and `null`
/// alone. It never reaches the output.
const EXACT: &str = "x-exact";

/// Draft 7, with its definitions under `definitions`.
pub fn draft07() -> SchemaSettings {
    keep_shape(SchemaSettings::draft07())
}

/// Draft 2019-09, with its definitions under `definitions`.
pub fn draft2019_09() -> SchemaSettings {
    keep_shape(SchemaSettings::draft2019_09()).with(|settings| {
        settings.definitions_path = "/definitions".into();
    })
}

/// Leaves out the `null` that an `Option` adds, for formats in which an absent field says it.
pub fn without_optional_nulls(mut settings: SchemaSettings) -> SchemaSettings {
    // First, as what remains of an `anyOf` may be a `$ref`, whose siblings a later one moves.
    settings.transforms.insert(0, Box::new(RemoveOptionalNulls));
    settings
}

/// Keeps the `const` and the `null` in `schema` as they are.
pub fn exact(mut schema: Schema) -> Schema {
    schema.insert(EXACT.to_string(), Value::Bool(true));
    schema
}

fn keep_shape(settings: SchemaSettings) -> SchemaSettings {
    settings.with_transform(KeepShape)
}

/// Writes a fixed value as an `enum` of one, a paragraph of a description on one line, and the
/// required fields in alphabetical order.
#[derive(Clone, Debug)]
struct KeepShape;

impl Transform for KeepShape {
    fn transform(&mut self, schema: &mut Schema) {
        if schema.remove(EXACT).is_none()
            && let Some(value) = schema.remove("const")
        {
            schema.insert("enum".to_string(), Value::Array(vec![value]));
        }
        if let Some(Value::Array(required)) = schema.get_mut("required") {
            required.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        }
        if let Some(Value::String(description)) = schema.get_mut("description") {
            *description = description
                .split("\n\n")
                .map(|paragraph| paragraph.trim().replace('\n', " "))
                .filter(|paragraph| !paragraph.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
        }
        transform_subschemas(self, schema);
    }
}

#[derive(Clone, Debug)]
struct RemoveOptionalNulls;

impl Transform for RemoveOptionalNulls {
    fn transform(&mut self, schema: &mut Schema) {
        if schema.get(EXACT).is_none() {
            remove_null(schema);
        }
        transform_subschemas(self, schema);
    }
}

fn remove_null(schema: &mut Schema) {
    let null_schema = serde_json::json!({"type": "null"});
    for (key, null) in [
        ("type", &Value::from("null")),
        ("enum", &Value::Null),
        ("anyOf", &null_schema),
    ] {
        let Some(Value::Array(options)) = schema.get_mut(key) else {
            continue;
        };
        options.retain(|option| option != null);
        if options.len() > 1 || key == "enum" {
            continue;
        }
        let Some(only) = options.pop() else { continue };
        schema.remove(key);
        match only {
            // `anyOf` around a single schema says no more than that schema.
            Value::Object(inner) if key == "anyOf" => {
                for (key, value) in inner {
                    schema.ensure_object().entry(key).or_insert(value);
                }
            }
            only => {
                schema.insert(key.to_string(), only);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use schemars::JsonSchema;
    use schemars::SchemaGenerator;
    use serde_json::json;

    /// One paragraph
    /// on two lines.
    #[derive(JsonSchema)]
    #[allow(dead_code)]
    struct Sample {
        text: Option<String>,
        nested: Option<Nested>,
        #[schemars(schema_with = "one_or_null")]
        kept: Option<u8>,
        first: bool,
    }

    #[derive(JsonSchema)]
    #[serde(tag = "type")]
    #[allow(dead_code)]
    enum Nested {
        Only,
    }

    fn one_or_null(_: &mut SchemaGenerator) -> Schema {
        exact(schemars::json_schema!({"type": ["integer", "null"], "const": 1}))
    }

    #[test]
    fn schemas_keep_their_shape_and_only_exact_nulls() {
        let schema = without_optional_nulls(draft07())
            .into_generator()
            .into_root_schema_for::<Sample>();
        assert_eq!(
            schema.to_value(),
            json!({
                "$schema": "http://json-schema.org/draft-07/schema#",
                "title": "Sample",
                "description": "One paragraph on two lines.",
                "type": "object",
                "required": ["first", "kept"],
                "properties": {
                    "text": {"type": "string"},
                    "nested": {"$ref": "#/definitions/Nested"},
                    "kept": {"type": ["integer", "null"], "const": 1},
                    "first": {"type": "boolean"},
                },
                "definitions": {
                    "Nested": {
                        "oneOf": [{
                            "type": "object",
                            "properties": {"type": {"type": "string", "enum": ["Only"]}},
                            "required": ["type"],
                        }],
                    },
                },
            })
        );
    }
}
