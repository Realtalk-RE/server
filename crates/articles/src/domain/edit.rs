use super::{
    ArticleEdit, Block, EditorialError, GoUrl, Image, LAYOUT_IMAGE_LEFT, LAYOUT_IMAGE_RIGHT,
    LAYOUT_STACK, LAYOUT_TEXT_LEFT, LAYOUT_TEXT_RIGHT, LAYOUTS, Section, TOPICS, encode_body,
};

const MAX_HEADLINE_CHARS: usize = 200;
const MAX_DEK_CHARS: usize = 600;
const MAX_BLOCK_CHARS: usize = 5000;
const MAX_EDIT_BLOCKS: usize = 200;
const MAX_BODY_COLUMN_CHARS: usize = 20000;
const MAX_IMAGE_URL_BYTES: usize = 2048;
const MAX_CAPTION_CHARS: usize = 300;

fn invalid(reason: impl Into<String>) -> EditorialError {
    EditorialError::InvalidEdit(reason.into())
}

fn collapse_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn clean_edit(edit: &ArticleEdit) -> Result<ArticleEdit, EditorialError> {
    let mut clean = ArticleEdit {
        topic: edit.topic.trim().to_string(),
        headline: collapse_spaces(&edit.headline),
        dek: edit.dek.trim().to_string(),
        body: Vec::new(),
    };
    if clean.headline.is_empty() {
        return Err(invalid("Add a headline."));
    }
    if clean.headline.chars().count() > MAX_HEADLINE_CHARS {
        return Err(invalid(format!(
            "Keep the headline under {MAX_HEADLINE_CHARS} characters."
        )));
    }
    if clean.dek.is_empty() {
        return Err(invalid("Add a summary under the headline."));
    }
    if clean.dek.chars().count() > MAX_DEK_CHARS {
        return Err(invalid(format!(
            "Keep the summary under {MAX_DEK_CHARS} characters."
        )));
    }
    if !TOPICS.contains(&clean.topic.as_str()) {
        return Err(invalid("Pick a topic."));
    }
    let mut parts = 0;
    for section in &edit.body {
        if let Some(cleaned) = clean_section(section)? {
            parts += cleaned.parts.len();
            clean.body.push(cleaned);
        }
    }
    if parts > MAX_EDIT_BLOCKS {
        return Err(invalid(format!(
            "Keep the story under {MAX_EDIT_BLOCKS} paragraphs and pictures."
        )));
    }
    if encode_body(&clean.body).chars().count() + 3 * parts > MAX_BODY_COLUMN_CHARS {
        return Err(invalid(
            "This story is too long to save. Cut it down a little.",
        ));
    }
    Ok(clean)
}

fn clean_section(section: &Section) -> Result<Option<Section>, EditorialError> {
    let layout = match section.layout.trim() {
        "" => LAYOUT_STACK,
        layout => layout,
    };
    if !LAYOUTS.contains(&layout) {
        return Err(invalid("Pick a layout for each section."));
    }
    let mut parts = Vec::new();
    for part in &section.parts {
        if let Some(cleaned) = clean_block(part)? {
            parts.push(cleaned);
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    check_layout(layout, &parts)?;
    Ok(Some(Section {
        layout: layout.to_string(),
        parts,
    }))
}

fn check_layout(layout: &str, parts: &[Block]) -> Result<(), EditorialError> {
    let picture_beside_text =
        |picture: &Block, text: &Block| picture.image.is_some() && !text.text.is_empty();
    let is_paragraph =
        |block: &Block| !block.text.is_empty() && block.heading.is_empty() && block.image.is_none();
    match layout {
        LAYOUT_IMAGE_LEFT | LAYOUT_IMAGE_RIGHT => match parts {
            [first, second]
                if picture_beside_text(first, second) || picture_beside_text(second, first) =>
            {
                Ok(())
            }
            _ => Err(invalid(
                "A picture beside text needs one picture and one paragraph.",
            )),
        },
        LAYOUT_TEXT_LEFT | LAYOUT_TEXT_RIGHT => match parts {
            [first, second] if is_paragraph(first) && is_paragraph(second) => Ok(()),
            _ => Err(invalid("Side-by-side text needs exactly two paragraphs.")),
        },
        _ => Ok(()),
    }
}

fn clean_block(block: &Block) -> Result<Option<Block>, EditorialError> {
    let heading = block.heading.trim();
    let text = block.text.trim();
    let kinds = [!heading.is_empty(), !text.is_empty(), block.image.is_some()]
        .into_iter()
        .filter(|present| *present)
        .count();
    if kinds > 1 {
        return Err(invalid(
            "A block is a heading, a paragraph or a picture, not more than one.",
        ));
    }
    if let Some(image) = &block.image {
        return Ok(Some(Block {
            image: Some(clean_image(image)?),
            ..Block::default()
        }));
    }
    if heading.is_empty() && text.is_empty() {
        return Ok(None);
    }
    if heading.chars().count() + text.chars().count() > MAX_BLOCK_CHARS {
        return Err(invalid(format!(
            "Keep each paragraph under {MAX_BLOCK_CHARS} characters."
        )));
    }
    Ok(Some(Block {
        heading: heading.to_string(),
        text: text.to_string(),
        image: None,
    }))
}

fn clean_image(image: &Image) -> Result<Image, EditorialError> {
    let link = image.url.trim();
    let secure = GoUrl::parse(link)
        .is_some_and(|parsed| parsed.scheme == "https" && !parsed.host.is_empty());
    if !secure || link.len() > MAX_IMAGE_URL_BYTES {
        return Err(invalid("Each picture needs a secure image link."));
    }
    let alt = collapse_spaces(&image.alt);
    if alt.is_empty() {
        return Err(invalid("Add alt text describing each picture."));
    }
    let caption = collapse_spaces(&image.caption);
    if caption.chars().count() > MAX_CAPTION_CHARS {
        return Err(invalid(format!(
            "Keep each caption under {MAX_CAPTION_CHARS} characters."
        )));
    }
    Ok(Image {
        url: link.to_string(),
        alt,
        caption,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(body: Vec<Section>) -> ArticleEdit {
        ArticleEdit {
            topic: "Market".to_string(),
            headline: "  A   headline ".to_string(),
            dek: "A dek".to_string(),
            body,
        }
    }

    fn section(layout: &str, parts: Vec<Block>) -> Section {
        Section {
            layout: layout.to_string(),
            parts,
        }
    }

    fn picture(url: &str, alt: &str) -> Block {
        Block {
            image: Some(Image {
                url: url.to_string(),
                alt: alt.to_string(),
                caption: " a  caption ".to_string(),
            }),
            ..Block::default()
        }
    }

    fn reason(edit: ArticleEdit) -> String {
        match clean_edit(&edit) {
            Err(EditorialError::InvalidEdit(reason)) => reason,
            other => panic!("expected an invalid edit, got {other:?}"),
        }
    }

    #[test]
    fn edits_are_trimmed_and_empty_blocks_dropped() {
        let clean = clean_edit(&edit(vec![
            section("", vec![Block::text("  Para  "), Block::text("   ")]),
            section("stack", vec![Block::default()]),
        ]))
        .unwrap();
        assert_eq!(clean.headline, "A headline");
        assert_eq!(
            clean.body,
            vec![section("stack", vec![Block::text("Para")])]
        );
    }

    #[test]
    fn pictures_need_https_and_alt_text() {
        let clean = clean_edit(&edit(vec![section(
            "image-left",
            vec![
                picture("https://a.test/x.jpg", " a  house "),
                Block::text("T"),
            ],
        )]))
        .unwrap();
        let image = clean.body[0].parts[0].image.clone().unwrap();
        assert_eq!(
            (image.alt.as_str(), image.caption.as_str()),
            ("a house", "a caption")
        );
        for (url, alt, expected) in [
            (
                "http://a.test/x.jpg",
                "a",
                "Each picture needs a secure image link.",
            ),
            (
                "https:///x.jpg",
                "a",
                "Each picture needs a secure image link.",
            ),
            (
                "https://a.test/x.jpg",
                " ",
                "Add alt text describing each picture.",
            ),
        ] {
            let body = vec![section("stack", vec![picture(url, alt)])];
            assert_eq!(reason(edit(body)), expected, "{url}");
        }
    }

    #[test]
    fn layouts_are_checked() {
        let two_text = vec![Block::text("a"), Block::text("b")];
        assert!(clean_edit(&edit(vec![section("text-right", two_text.clone())])).is_ok());
        assert_eq!(
            reason(edit(vec![section("image-right", two_text)])),
            "A picture beside text needs one picture and one paragraph."
        );
        assert_eq!(
            reason(edit(vec![section("text-left", vec![Block::text("a")])])),
            "Side-by-side text needs exactly two paragraphs."
        );
        assert_eq!(
            reason(edit(vec![section("grid", vec![Block::text("a")])])),
            "Pick a layout for each section."
        );
        let mixed = Block {
            heading: "h".to_string(),
            text: "t".to_string(),
            image: None,
        };
        assert_eq!(
            reason(edit(vec![section("stack", vec![mixed])])),
            "A block is a heading, a paragraph or a picture, not more than one."
        );
    }

    #[test]
    fn limits_match_the_database() {
        let mut bad = edit(Vec::new());
        bad.headline = " ".to_string();
        assert_eq!(reason(bad), "Add a headline.");
        let mut bad = edit(Vec::new());
        bad.headline = "é".repeat(201);
        assert_eq!(reason(bad), "Keep the headline under 200 characters.");
        let mut bad = edit(Vec::new());
        bad.dek = String::new();
        assert_eq!(reason(bad), "Add a summary under the headline.");
        let mut bad = edit(Vec::new());
        bad.topic = "Sports".to_string();
        assert_eq!(reason(bad), "Pick a topic.");
        let many = vec![section("stack", vec![Block::text("a"); 201])];
        assert_eq!(
            reason(edit(many)),
            "Keep the story under 200 paragraphs and pictures."
        );
        let long = vec![section("stack", vec![Block::text("a".repeat(5001))])];
        assert_eq!(
            reason(edit(long)),
            "Keep each paragraph under 5000 characters."
        );
        let huge = vec![section("stack", vec![Block::text("a".repeat(4000)); 5])];
        assert_eq!(
            reason(edit(huge)),
            "This story is too long to save. Cut it down a little."
        );
    }
}
