use serde_json::Value;

use super::{Block, LAYOUT_STACK, Section};

pub fn encode_body(sections: &[Section]) -> String {
    let encoded = serde_json::to_string(sections).unwrap_or_else(|_| "[]".to_string());
    encoded
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn decode_section(element: &Value) -> Option<Section> {
    if element.is_null() {
        return Some(Section {
            layout: LAYOUT_STACK.to_string(),
            parts: vec![Block::default()],
        });
    }
    let object = element.as_object()?;
    if object.contains_key("parts") {
        return serde_json::from_value(element.clone()).ok();
    }
    let block: Block = serde_json::from_value(element.clone()).ok()?;
    Some(Section {
        layout: LAYOUT_STACK.to_string(),
        parts: vec![block],
    })
}

pub fn decode_body(raw: &Value) -> Vec<Section> {
    raw.as_array()
        .and_then(|elements| elements.iter().map(decode_section).collect())
        .unwrap_or_default()
}

pub fn stack_sections(blocks: Vec<Block>) -> Vec<Section> {
    if blocks.is_empty() {
        return Vec::new();
    }
    vec![Section {
        layout: LAYOUT_STACK.to_string(),
        parts: blocks,
    }]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::domain::Image;

    #[test]
    fn legacy_flat_blocks_become_stack_sections() {
        let sections = decode_body(&json!([{"heading": "Head"}, {"text": "Para"}]));
        assert_eq!(sections.len(), 2);
        assert_eq!(sections[0].layout, LAYOUT_STACK);
        assert_eq!(sections[0].parts, vec![Block::heading("Head")]);
        assert_eq!(sections[1].parts, vec![Block::text("Para")]);
    }

    #[test]
    fn sections_round_trip() {
        let sections = vec![Section {
            layout: "image-left".to_string(),
            parts: vec![
                Block {
                    image: Some(Image {
                        url: "https://a.test/x.jpg".to_string(),
                        alt: "A".to_string(),
                        caption: String::new(),
                    }),
                    ..Block::default()
                },
                Block::text("a <b> & c"),
            ],
        }];
        let encoded = encode_body(&sections);
        assert!(encoded.contains("a \\u003cb\\u003e \\u0026 c"));
        assert!(!encoded.contains("caption"));
        let value: Value = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decode_body(&value), sections);
        assert_eq!(encode_body(&[]), "[]");
    }

    #[test]
    fn broken_bodies_decode_to_nothing() {
        for raw in [json!({}), json!("x"), json!([1]), json!([{"text": 3}])] {
            assert!(decode_body(&raw).is_empty(), "{raw}");
        }
    }
}
