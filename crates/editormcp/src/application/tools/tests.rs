use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rt_articles::{Block, EditAuthor, EditChannel, Image, PictureMirror};
use rt_uploads::{MirrorError, PictureRejected};
use uuid::Uuid;

use super::{ArticleToolsService, ArticleUpdate, merge_edit};
use crate::application::test_support::{FakeEditorial, paragraph, sample_article, stack};
use crate::domain::ToolError;

const STORED: &str = "https://cdn.test/articles/x/stored.jpg";

enum Outcome {
    Stored,
    Rejected(&'static str),
    Broken,
}

struct FakePictures {
    requested: Mutex<Vec<String>>,
    outcome: Outcome,
}

#[async_trait]
impl PictureMirror for FakePictures {
    async fn mirror(&self, _: Uuid, source_url: &str) -> Result<String, MirrorError> {
        self.requested.lock().unwrap().push(source_url.to_string());
        match self.outcome {
            Outcome::Stored => Ok(STORED.to_string()),
            Outcome::Rejected(reason) => Err(MirrorError::Rejected(PictureRejected {
                reason: reason.to_string(),
            })),
            Outcome::Broken => Err(MirrorError::Failed(anyhow::anyhow!("bucket unreachable"))),
        }
    }
}

fn pictures(outcome: Outcome) -> Arc<FakePictures> {
    Arc::new(FakePictures {
        requested: Mutex::new(Vec::new()),
        outcome,
    })
}

fn picture(url: &str) -> Block {
    Block {
        image: Some(Image {
            url: url.to_string(),
            alt: "Mortgage chart".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn setup() -> (Arc<FakeEditorial>, ArticleToolsService, Uuid) {
    let editorial = Arc::new(FakeEditorial::holding(sample_article()));
    let id = editorial.article().id;
    let tools = ArticleToolsService::new(editorial.clone(), "");
    (editorial, tools, id)
}

fn author() -> EditAuthor {
    EditAuthor {
        clerk_user_id: "user_editor".to_string(),
        via: EditChannel::Claude,
    }
}

fn with_picture(id: Uuid, url: &str) -> ArticleUpdate {
    ArticleUpdate {
        article: id.to_string(),
        body: Some(stack(vec![
            paragraph("Rates moved this week."),
            picture(url),
        ])),
        ..Default::default()
    }
}

fn headline_only(id: Uuid) -> ArticleUpdate {
    ArticleUpdate {
        article: id.to_string(),
        headline: Some("New headline".to_string()),
        ..Default::default()
    }
}

async fn refusal(tools: &ArticleToolsService, update: ArticleUpdate) -> String {
    match tools.update(update, &author()).await {
        Err(error) => error.user_message(),
        Ok(_) => panic!("expected the edit to be refused"),
    }
}

#[test]
fn merging_keeps_fields_left_out() {
    let current = sample_article();
    let merged = merge_edit(
        &current,
        ArticleUpdate {
            headline: Some("New".to_string()),
            ..Default::default()
        },
    );
    assert_eq!(merged.headline, "New");
    assert_eq!(merged.topic, "Local");
    assert_eq!(merged.dek, "Old dek");
    assert_eq!(merged.body.len(), 1);
    let cleared = merge_edit(
        &current,
        ArticleUpdate {
            body: Some(Vec::new()),
            ..Default::default()
        },
    );
    assert!(cleared.body.is_empty());
}

#[tokio::test]
async fn an_external_picture_is_copied_before_saving() {
    let (editorial, tools, id) = setup();
    let mirror = pictures(Outcome::Stored);
    let tools = tools.with_pictures(mirror.clone());
    let update = with_picture(id, "https://news.test/chart.jpg");
    tools.update(update, &author()).await.unwrap();
    assert_eq!(
        *mirror.requested.lock().unwrap(),
        ["https://news.test/chart.jpg"]
    );
    let saved = editorial.article().body[0].parts[1].image.clone().unwrap();
    assert_eq!(saved.url, STORED);
    assert_eq!(saved.alt, "Mortgage chart");
}

#[tokio::test]
async fn a_rejected_picture_refuses_the_whole_edit() {
    let (editorial, tools, id) = setup();
    let tools = tools.with_pictures(pictures(Outcome::Rejected(
        "the picture is larger than 10 MB",
    )));
    let message = refusal(&tools, with_picture(id, "https://news.test/huge.jpg")).await;
    assert_eq!(
        message,
        "Couldn't copy the picture at https://news.test/huge.jpg into storage: the picture is larger than 10 MB. Use another picture link, or leave the picture out."
    );
    assert!(editorial.authors.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_storage_failure_asks_for_a_retry() {
    let (_, tools, id) = setup();
    let tools = tools.with_pictures(pictures(Outcome::Broken));
    let message = refusal(&tools, with_picture(id, "https://news.test/chart.jpg")).await;
    assert!(message.contains("try again"), "{message}");
}

#[tokio::test]
async fn pictures_are_refused_when_storage_is_off() {
    let (editorial, tools, id) = setup();
    let message = refusal(&tools, with_picture(id, "https://news.test/chart.jpg")).await;
    assert!(
        message.contains("picture storage isn't set up"),
        "{message}"
    );
    assert!(editorial.authors.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_headline_edit_leaves_existing_pictures_alone() {
    let mut article = sample_article();
    article.body = stack(vec![picture("https://news.test/old-dead-link.jpg")]);
    let editorial = Arc::new(FakeEditorial::holding(article.clone()));
    let mirror = pictures(Outcome::Rejected("the link is dead"));
    let tools = ArticleToolsService::new(editorial.clone(), "https://www.example.test")
        .with_pictures(mirror.clone());
    tools
        .update(headline_only(article.id), &author())
        .await
        .unwrap();
    assert!(mirror.requested.lock().unwrap().is_empty());
    let saved = editorial.article();
    assert_eq!(saved.headline, "New headline");
    assert_eq!(
        saved.body[0].parts[0].image.as_ref().unwrap().url,
        "https://news.test/old-dead-link.jpg"
    );
}

#[tokio::test]
async fn bad_references_and_statuses_are_named() {
    let (_, tools, id) = setup();
    let status = tools.set_status(&id.to_string(), "live").await.err();
    assert!(matches!(status, Some(ToolError::InvalidStatus)));
    let revision = tools
        .restore(&id.to_string(), "nope", &author())
        .await
        .err();
    assert!(matches!(revision, Some(ToolError::BadRevisionRef)));
}
