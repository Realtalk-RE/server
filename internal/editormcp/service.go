package editormcp

import (
	"context"
	"errors"
	"fmt"
	"net/url"
	"slices"
	"strings"
	"time"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
	"github.com/BetterGuests/BetterGuests-Server/internal/uploads"
)

var (
	ErrNoArticleRef   = errors.New("name the article by its id, slug or link")
	ErrBadRevisionRef = errors.New("revision_id is not a revision id")
	ErrInvalidStatus  = errors.New("status must be published, pending_review or rejected")
)

const WritingGuide = `RealTalk writes for buy-and-hold real estate investors and landlords: practical, plain-language, in the spirit of BRRRR investing (buy, rehab, rent, refinance, repeat).

Voice
- Short sentences, plain words, no hype, no advice to buy or sell.
- RealTalk's own voice under the "RealTalk Staff" byline. Never write as, name or imitate a real outside author.

Facts
- Every article rewrites one source story, which stays linked on the page. Keep to the facts that source supports. Do not add numbers, names, dates or quotes it does not contain.

Shape
- Headline: short and specific, under 90 characters (the hard limit is 200).
- Summary (dek): one or two sentences expanding on the headline. Required, under 600 characters.
- Body: 150 to 350 words. Open with one or two paragraphs saying what happened (no section head). Then one or two sections with a short plain head, two to five words, such as "What it means for landlords", on why it matters to investors.
- Each body block is a section head or a paragraph, never both. Each paragraph stays under 5,000 characters.
- Topic is exactly one of: Local, Market, Policy, Rates, Investing.

Workflow
- Read an article with get_article before you change it, and change only what you were asked to.
- A published article changes for readers the moment you save it. pending_review is the queue of stories nobody has approved yet; rejected keeps a story off the site.
- Every save keeps the previous words as a revision, so restore_article_revision can undo a mistake.`

const ServerInstructions = `You are connected to the RealTalk newsroom (realtalkrealestate.com/news), as one of its editors.

Before writing, call get_writing_guide. Before changing an article, call get_article so you edit its current text.

- Edits to a published article go live as soon as you save. Say so before saving, and only edit what the person asked for.
- Never publish, reject or move an article back to the queue unless the person asked you to in this conversation.
- Every edit keeps the previous version, so restore_article_revision can undo a mistake.
- The source link, outlet and sentiment can't be changed here, and new articles can't be created here: stories come from the news pipeline.
- Report back with the headline, status and the link. Don't paste the whole story unless asked.`

type ArticleToolsService struct {
	editorial Editorial
	siteURL   string
	pictures  articles.ImageMirror
}

type ErrPictureNotCopied struct {
	URL    string
	Reason string
}

func (err ErrPictureNotCopied) Error() string {
	return fmt.Sprintf("Couldn't copy the picture at %s into storage: %s. Use another picture link, or leave the picture out.", err.URL, err.Reason)
}

func NewArticleToolsService(editorial Editorial, siteURL string) *ArticleToolsService {
	return &ArticleToolsService{editorial: editorial, siteURL: strings.TrimRight(siteURL, "/")}
}

func (service *ArticleToolsService) WithPictures(pictures articles.ImageMirror) *ArticleToolsService {
	service.pictures = pictures
	return service
}

func ParseArticleRef(ref string) (uuid.UUID, error) {
	ref = strings.TrimSpace(ref)
	if parsed, err := url.Parse(ref); err == nil && parsed.Host != "" {
		ref = parsed.Path
	}
	ref = strings.Trim(ref, "/")
	if index := strings.LastIndex(ref, "/"); index >= 0 {
		ref = ref[index+1:]
	}
	if id, err := uuid.Parse(ref); err == nil {
		return id, nil
	}
	if id, ok := articles.IDFromSlug(ref); ok {
		return id, nil
	}
	return uuid.Nil, ErrNoArticleRef
}

func parseListStatus(value string) (articles.Status, error) {
	if strings.TrimSpace(value) == "" {
		return articles.StatusPublished, nil
	}
	status, err := articles.ParseStatus(strings.TrimSpace(value))
	if err != nil {
		return "", ErrInvalidStatus
	}
	return status, nil
}

func (service *ArticleToolsService) articleURL(article articles.Article) string {
	if service.siteURL == "" {
		return ""
	}
	return service.siteURL + "/news/" + articles.Slug(article)
}

func toBodySections(sections []articles.Section) []BodySection {
	out := make([]BodySection, 0, len(sections))
	for _, section := range sections {
		parts := make([]BodyPart, 0, len(section.Parts))
		for _, part := range section.Parts {
			parts = append(parts, toBodyPart(part))
		}
		out = append(out, BodySection{Layout: section.Layout, Parts: parts})
	}
	return out
}

func toBodyPart(part articles.Block) BodyPart {
	converted := BodyPart{Heading: part.Heading, Text: part.Text}
	if part.Image != nil {
		converted.Image = &BodyImage{URL: part.Image.URL, Alt: part.Image.Alt, Caption: part.Image.Caption}
	}
	return converted
}

func fromBodySections(sections []BodySection) []articles.Section {
	out := make([]articles.Section, 0, len(sections))
	for _, section := range sections {
		parts := make([]articles.Block, 0, len(section.Parts))
		for _, part := range section.Parts {
			parts = append(parts, fromBodyPart(part))
		}
		out = append(out, articles.Section{Layout: section.Layout, Parts: parts})
	}
	return out
}

func fromBodyPart(part BodyPart) articles.Block {
	converted := articles.Block{Heading: part.Heading, Text: part.Text}
	if part.Image != nil {
		converted.Image = &articles.Image{URL: part.Image.URL, Alt: part.Image.Alt, Caption: part.Image.Caption}
	}
	return converted
}

func (service *ArticleToolsService) view(article articles.Article) ArticleView {
	return ArticleView{
		ID:             article.ID.String(),
		Slug:           articles.Slug(article),
		URL:            service.articleURL(article),
		Status:         string(article.Status),
		Topic:          article.Topic,
		Headline:       article.Headline,
		Dek:            article.Dek,
		Body:           toBodySections(article.Body),
		SourceURL:      article.SourceURL,
		SourceOutlet:   article.SourceOutlet,
		SentimentLabel: article.SentimentLabel,
		PublishedAt:    article.PublishedAt.UTC().Format(time.RFC3339),
	}
}

func (service *ArticleToolsService) summary(article articles.Article) ArticleSummary {
	return ArticleSummary{
		ID:          article.ID.String(),
		Slug:        articles.Slug(article),
		URL:         service.articleURL(article),
		Status:      string(article.Status),
		Topic:       article.Topic,
		Headline:    article.Headline,
		PublishedAt: article.PublishedAt.UTC().Format(time.RFC3339),
	}
}

func liveNote(status articles.Status) string {
	if status == articles.StatusPublished {
		return "Saved. This article is published, so readers see the new version now."
	}
	return "Saved. This article isn't published, so readers don't see it yet."
}

func sortedTopics() []string {
	topics := make([]string, 0, len(articles.Topics))
	for topic := range articles.Topics {
		topics = append(topics, topic)
	}
	slices.Sort(topics)
	return topics
}

func (service *ArticleToolsService) Guide() WritingGuideOutput {
	return WritingGuideOutput{Guide: WritingGuide, Topics: sortedTopics()}
}

func (service *ArticleToolsService) List(ctx context.Context, input ListArticlesInput) (ListArticlesOutput, error) {
	status, err := parseListStatus(input.Status)
	if err != nil {
		return ListArticlesOutput{}, err
	}
	found, err := service.editorial.List(ctx, status, input.Limit)
	if err != nil {
		return ListArticlesOutput{}, err
	}
	out := ListArticlesOutput{Articles: make([]ArticleSummary, 0, len(found))}
	for _, article := range found {
		out.Articles = append(out.Articles, service.summary(article))
	}
	return out, nil
}

func (service *ArticleToolsService) Get(ctx context.Context, input ArticleRef) (ArticleOutput, error) {
	id, err := ParseArticleRef(input.Article)
	if err != nil {
		return ArticleOutput{}, err
	}
	article, err := service.editorial.Get(ctx, id)
	if err != nil {
		return ArticleOutput{}, err
	}
	return ArticleOutput{Article: service.view(article)}, nil
}

func MergeEdit(current articles.Article, input UpdateArticleInput) articles.ArticleEdit {
	edit := articles.ArticleEdit{Topic: current.Topic, Headline: current.Headline, Dek: current.Dek, Body: current.Body}
	if input.Topic != nil {
		edit.Topic = *input.Topic
	}
	if input.Headline != nil {
		edit.Headline = *input.Headline
	}
	if input.Dek != nil {
		edit.Dek = *input.Dek
	}
	if input.Body != nil {
		edit.Body = fromBodySections(*input.Body)
	}
	return edit
}

func (service *ArticleToolsService) Update(ctx context.Context, input UpdateArticleInput, author articles.EditAuthor) (ArticleOutput, error) {
	id, err := ParseArticleRef(input.Article)
	if err != nil {
		return ArticleOutput{}, err
	}
	current, err := service.editorial.Get(ctx, id)
	if err != nil {
		return ArticleOutput{}, err
	}
	edit := MergeEdit(current, input)
	body, err := service.storePictures(ctx, id, edit.Body, pictureLinks(current.Body))
	if err != nil {
		return ArticleOutput{}, err
	}
	edit.Body = body
	saved, err := service.editorial.Edit(ctx, id, edit, author)
	if err != nil {
		return ArticleOutput{}, err
	}
	return ArticleOutput{Article: service.view(saved), Note: liveNote(saved.Status)}, nil
}

func pictureLinks(sections []articles.Section) map[string]bool {
	links := map[string]bool{}
	for _, section := range sections {
		for _, part := range section.Parts {
			if part.Image != nil {
				links[part.Image.URL] = true
			}
		}
	}
	return links
}

func (service *ArticleToolsService) storePictures(ctx context.Context, id uuid.UUID, sections []articles.Section, kept map[string]bool) ([]articles.Section, error) {
	stored := make([]articles.Section, 0, len(sections))
	for _, section := range sections {
		parts := make([]articles.Block, 0, len(section.Parts))
		for _, part := range section.Parts {
			if part.Image != nil && !kept[part.Image.URL] {
				picture, err := service.storePicture(ctx, id, *part.Image)
				if err != nil {
					return nil, err
				}
				part.Image = &picture
			}
			parts = append(parts, part)
		}
		stored = append(stored, articles.Section{Layout: section.Layout, Parts: parts})
	}
	return stored, nil
}

func (service *ArticleToolsService) storePicture(ctx context.Context, id uuid.UUID, image articles.Image) (articles.Image, error) {
	if service.pictures == nil {
		return articles.Image{}, ErrPictureNotCopied{URL: image.URL, Reason: "picture storage isn't set up on this server"}
	}
	link, err := service.pictures.Mirror(ctx, id, image.URL)
	if err != nil {
		var rejected uploads.PictureRejectedError
		if errors.As(err, &rejected) {
			return articles.Image{}, ErrPictureNotCopied{URL: image.URL, Reason: rejected.Reason}
		}
		return articles.Image{}, ErrPictureNotCopied{URL: image.URL, Reason: "storage failed, so try again in a moment"}
	}
	image.URL = link
	return image, nil
}

func statusNote(status articles.Status) string {
	switch status {
	case articles.StatusPublished:
		return "Published. Readers can see it now."
	case articles.StatusRejected:
		return "Rejected. It's off the site and out of the review queue."
	default:
		return "Moved back to the review queue. Readers can't see it."
	}
}

func (service *ArticleToolsService) SetStatus(ctx context.Context, input SetStatusInput) (SetStatusOutput, error) {
	id, err := ParseArticleRef(input.Article)
	if err != nil {
		return SetStatusOutput{}, err
	}
	status, err := articles.ParseStatus(strings.TrimSpace(input.Status))
	if err != nil {
		return SetStatusOutput{}, ErrInvalidStatus
	}
	if err := service.editorial.SetStatus(ctx, id, status); err != nil {
		return SetStatusOutput{}, err
	}
	return SetStatusOutput{ID: id.String(), Status: string(status), Note: statusNote(status)}, nil
}

func (service *ArticleToolsService) Revisions(ctx context.Context, input ListRevisionsInput) (ListRevisionsOutput, error) {
	id, err := ParseArticleRef(input.Article)
	if err != nil {
		return ListRevisionsOutput{}, err
	}
	if _, err := service.editorial.Get(ctx, id); err != nil {
		return ListRevisionsOutput{}, err
	}
	found, err := service.editorial.Revisions(ctx, id, input.Limit)
	if err != nil {
		return ListRevisionsOutput{}, err
	}
	out := ListRevisionsOutput{Revisions: make([]RevisionView, 0, len(found))}
	for _, revision := range found {
		out.Revisions = append(out.Revisions, RevisionView{
			ID:        revision.ID.String(),
			Headline:  revision.Content.Headline,
			EditedVia: string(revision.EditedVia),
			EditedBy:  revision.EditedBy,
			SavedAt:   revision.SavedAt.UTC().Format(time.RFC3339),
		})
	}
	return out, nil
}

func (service *ArticleToolsService) Restore(ctx context.Context, input RestoreRevisionInput, author articles.EditAuthor) (ArticleOutput, error) {
	id, err := ParseArticleRef(input.Article)
	if err != nil {
		return ArticleOutput{}, err
	}
	revisionID, err := uuid.Parse(strings.TrimSpace(input.RevisionID))
	if err != nil {
		return ArticleOutput{}, ErrBadRevisionRef
	}
	saved, err := service.editorial.Restore(ctx, id, revisionID, author)
	if err != nil {
		return ArticleOutput{}, err
	}
	return ArticleOutput{Article: service.view(saved), Note: liveNote(saved.Status)}, nil
}

func UserFacingError(err error) error {
	var invalid articles.ErrInvalidEdit
	var picture ErrPictureNotCopied
	switch {
	case errors.As(err, &invalid):
		return errors.New(invalid.Reason)
	case errors.Is(err, articles.ErrArticleNotFound):
		return errors.New("no article with that id or slug")
	case errors.Is(err, articles.ErrRevisionNotFound):
		return errors.New("that revision isn't one of this article's")
	case errors.As(err, &picture):
		return picture
	case errors.Is(err, ErrNoArticleRef), errors.Is(err, ErrBadRevisionRef), errors.Is(err, ErrInvalidStatus):
		return err
	default:
		return fmt.Errorf("something went wrong on the RealTalk server; try again")
	}
}

const (
	protectedResourcePath = "/.well-known/oauth-protected-resource"
	mcpPath               = "/mcp"
)

var ErrMCPNotConfigured = errors.New("MCP_AUTHORIZATION_SERVER is not set")

func wellKnownURL(resourceURL string) string {
	parsed, err := url.Parse(resourceURL)
	if err != nil || parsed.Host == "" {
		return ""
	}
	return parsed.Scheme + "://" + parsed.Host + protectedResourcePath + strings.TrimRight(parsed.Path, "/")
}

func ConfigFromEnv(lookup func(string) string) (Config, error) {
	authorizationServer := strings.TrimRight(strings.TrimSpace(lookup("MCP_AUTHORIZATION_SERVER")), "/")
	if authorizationServer == "" {
		return Config{}, ErrMCPNotConfigured
	}
	resourceURL := strings.TrimSpace(lookup("MCP_RESOURCE_URL"))
	if resourceURL == "" {
		base := strings.TrimRight(strings.TrimSpace(lookup("BASE_URL")), "/")
		if base == "" {
			return Config{}, errors.New("set MCP_RESOURCE_URL or BASE_URL so the MCP endpoint knows its public address")
		}
		resourceURL = base + mcpPath
	}
	for name, value := range map[string]string{"MCP_AUTHORIZATION_SERVER": authorizationServer, "MCP_RESOURCE_URL": resourceURL} {
		if parsed, err := url.Parse(value); err != nil || parsed.Scheme == "" || parsed.Host == "" {
			return Config{}, fmt.Errorf("%s must be an absolute URL", name)
		}
	}
	if parsed, _ := url.Parse(resourceURL); strings.Trim(parsed.Path, "/") == "" {
		return Config{}, errors.New("MCP_RESOURCE_URL needs a path, such as https://api.example.com/mcp")
	}
	return Config{
		ResourceURL:         resourceURL,
		AuthorizationServer: authorizationServer,
		SiteURL:             strings.TrimRight(strings.TrimSpace(lookup("SITE_URL")), "/"),
	}, nil
}
