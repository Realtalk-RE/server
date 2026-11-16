package editormcp

import (
	"context"
	"errors"
	"strings"
	"testing"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
)

const storedPictureURL = "https://cdn.test/articles/x/stored.jpg"

type fakePictures struct {
	requested []string
	err       error
}

func (fake *fakePictures) Mirror(_ context.Context, _ uuid.UUID, sourceURL string) (string, error) {
	fake.requested = append(fake.requested, sourceURL)
	if fake.err != nil {
		return "", fake.err
	}
	return storedPictureURL, nil
}

func pictureTestArticle() articles.Article {
	return articles.Article{
		ID:       uuid.MustParse("6f1d7a52-3c8e-4f0e-9a51-2b7d9c0e1a44"),
		Topic:    "Rates",
		Headline: "Old headline",
		Dek:      "Old dek.",
		Status:   articles.StatusPendingReview,
	}
}

func pictureBody(url string) *[]BodySection {
	body := []BodySection{{
		Layout: articles.LayoutStack,
		Parts: []BodyPart{
			{Text: "Rates moved this week."},
			{Image: &BodyImage{URL: url, Alt: "Mortgage chart"}},
		},
	}}
	return &body
}

func TestUpdateCopiesExternalPictureIntoBucketBeforeSaving(t *testing.T) {
	editorial := &fakeEditorial{article: pictureTestArticle()}
	pictures := &fakePictures{}
	tools := NewArticleToolsService(editorial, "https://www.example.test").WithPictures(pictures)

	article := editorial.article
	_, err := tools.Update(context.Background(), UpdateArticleInput{Article: article.ID.String(), Body: pictureBody("https://news.test/chart.jpg")}, articles.EditAuthor{})
	if err != nil {
		t.Fatal(err)
	}
	if len(pictures.requested) != 1 || pictures.requested[0] != "https://news.test/chart.jpg" {
		t.Fatalf("mirror requested %v", pictures.requested)
	}
	saved := editorial.article.Body[0].Parts[1].Image
	if saved == nil || saved.URL != storedPictureURL || saved.Alt != "Mortgage chart" {
		t.Fatalf("saved picture = %+v", saved)
	}
}

func TestUpdateRefusesWhenPictureCannotBeCopied(t *testing.T) {
	editorial := &fakeEditorial{article: pictureTestArticle()}
	pictures := &fakePictures{err: uploads.PictureRejectedError{Reason: "the picture is larger than 10 MB"}}
	tools := NewArticleToolsService(editorial, "").WithPictures(pictures)

	_, err := tools.Update(context.Background(), UpdateArticleInput{Article: editorial.article.ID.String(), Body: pictureBody("https://news.test/huge.jpg")}, articles.EditAuthor{})
	if err == nil {
		t.Fatal("expected the edit to be refused")
	}
	message := UserFacingError(err).Error()
	if !strings.Contains(message, "Couldn't copy the picture at https://news.test/huge.jpg") || !strings.Contains(message, "larger than 10 MB") {
		t.Fatalf("message = %q", message)
	}
	if editorial.article.Headline != "Old headline" {
		t.Fatalf("article changed despite refused picture: %q", editorial.article.Headline)
	}
}

func TestUpdateReportsStorageFailureAsRetryable(t *testing.T) {
	editorial := &fakeEditorial{article: pictureTestArticle()}
	tools := NewArticleToolsService(editorial, "").WithPictures(&fakePictures{err: errors.New("bucket unreachable")})

	_, err := tools.Update(context.Background(), UpdateArticleInput{Article: editorial.article.ID.String(), Body: pictureBody("https://news.test/chart.jpg")}, articles.EditAuthor{})
	if message := UserFacingError(err).Error(); !strings.Contains(message, "try again") {
		t.Fatalf("message = %q", message)
	}
}

func TestUpdateRefusesPicturesWhenStorageIsOff(t *testing.T) {
	editorial := &fakeEditorial{article: pictureTestArticle()}
	tools := NewArticleToolsService(editorial, "")

	_, err := tools.Update(context.Background(), UpdateArticleInput{Article: editorial.article.ID.String(), Body: pictureBody("https://news.test/chart.jpg")}, articles.EditAuthor{})
	if err == nil || !strings.Contains(UserFacingError(err).Error(), "picture storage isn't set up") {
		t.Fatalf("err = %v", err)
	}
	if len(editorial.authors) != 0 {
		t.Fatal("an edit with an uncopied picture was saved")
	}
}

func TestUpdateWithoutPicturesDoesNotCallStorage(t *testing.T) {
	editorial := &fakeEditorial{article: pictureTestArticle()}
	pictures := &fakePictures{}
	tools := NewArticleToolsService(editorial, "").WithPictures(pictures)
	headline := "New headline"

	if _, err := tools.Update(context.Background(), UpdateArticleInput{Article: editorial.article.ID.String(), Headline: &headline}, articles.EditAuthor{}); err != nil {
		t.Fatal(err)
	}
	if len(pictures.requested) != 0 {
		t.Fatalf("storage called for a text-only edit: %v", pictures.requested)
	}
}

func TestHeadlineOnlyEditLeavesExistingPicturesAlone(t *testing.T) {
	article := pictureTestArticle()
	article.Body = []articles.Section{{Layout: articles.LayoutStack, Parts: []articles.Block{
		{Text: "Rates moved this week."},
		{Image: &articles.Image{URL: "https://news.test/old-dead-link.jpg", Alt: "Old chart"}},
	}}}
	editorial := &fakeEditorial{article: article}
	pictures := &fakePictures{err: uploads.PictureRejectedError{Reason: "the link is dead"}}
	tools := NewArticleToolsService(editorial, "https://www.example.test").WithPictures(pictures)

	headline := "New headline"
	_, err := tools.Update(context.Background(), UpdateArticleInput{Article: article.ID.String(), Headline: &headline}, articles.EditAuthor{})
	if err != nil {
		t.Fatalf("headline-only edit should not copy pictures: %v", err)
	}
	if len(pictures.requested) != 0 {
		t.Fatalf("mirror requested %v, want none", pictures.requested)
	}
	if editorial.article.Headline != "New headline" || editorial.article.Body[0].Parts[1].Image.URL != "https://news.test/old-dead-link.jpg" {
		t.Fatalf("saved article = %+v", editorial.article)
	}
}
