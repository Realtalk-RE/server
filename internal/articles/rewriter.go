package articles

import (
	"bytes"
	"context"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"strings"
	"time"
)

// anthropicEndpoint is Claude's Messages API.
const anthropicEndpoint = "https://api.anthropic.com/v1/messages"

// anthropicVersion is the API version header Claude's Messages API requires.
const anthropicVersion = "2023-06-01"

// defaultAnthropicModel is used when ANTHROPIC_MODEL isn't set.
const defaultAnthropicModel = "claude-sonnet-5-5"

// rewriteRequestTimeout bounds a single rewrite call.
const rewriteRequestTimeout = 90 * time.Second

const rewriteMaxTokens = 8192

// maxBodyBlocks and maxBlockChars bound what the rewriter may put in a body,
// well inside the body column's 20,000-character check.
const (
	maxBodyBlocks = 16
	maxBlockChars = 1200
)

// Config holds the settings needed to call Claude for article rewriting.
type Config struct {
	AnthropicAPIKey string
	AnthropicModel  string
	// AnthropicWorkspaceID is sent as the anthropic-workspace-id header. Only
	// needed when the API key isn't scoped to a workspace.
	AnthropicWorkspaceID string
}

// ConfigFromEnv builds a Config from environment variables.
func ConfigFromEnv() (Config, error) {
	return configFromLookup(os.Getenv)
}

func configFromLookup(lookup func(string) string) (Config, error) {
	apiKey := strings.TrimSpace(lookup("ANTHROPIC_API_KEY"))
	if apiKey == "" {
		return Config{}, errors.New("ANTHROPIC_API_KEY is required")
	}
	model := strings.TrimSpace(lookup("ANTHROPIC_MODEL"))
	if model == "" {
		model = defaultAnthropicModel
	}
	return Config{
		AnthropicAPIKey:      apiKey,
		AnthropicModel:       model,
		AnthropicWorkspaceID: strings.TrimSpace(lookup("ANTHROPIC_WORKSPACE_ID")),
	}, nil
}

// AnthropicRewriter rewrites a scraped FeedItem into RealTalk-voiced copy by
// calling Claude's Messages API directly over HTTP - a thin client, the same
// shape as notifications.ResendEmailSender, rather than pulling in an SDK
// dependency for one request type.
type AnthropicRewriter struct {
	apiKey      string
	workspaceID string
	model       string
	endpoint    string
	httpClient  *http.Client
}

// NewAnthropicRewriter returns a rewriter backed by cfg.
func NewAnthropicRewriter(cfg Config) *AnthropicRewriter {
	return &AnthropicRewriter{
		apiKey:      cfg.AnthropicAPIKey,
		workspaceID: cfg.AnthropicWorkspaceID,
		model:       cfg.AnthropicModel,
		endpoint:    anthropicEndpoint,
		httpClient:  &http.Client{Timeout: rewriteRequestTimeout},
	}
}

//go:embed david_voice.md
var davidVoice string

type messagesRequest struct {
	Model     string         `json:"model"`
	MaxTokens int            `json:"max_tokens"`
	System    []systemBlock  `json:"system,omitempty"`
	Messages  []messageParam `json:"messages"`
}

type systemBlock struct {
	Type         string        `json:"type"`
	Text         string        `json:"text"`
	CacheControl *cacheControl `json:"cache_control,omitempty"`
}

type cacheControl struct {
	Type string `json:"type"`
}

func voiceSystemBlocks() []systemBlock {
	return []systemBlock{{Type: "text", Text: davidVoice, CacheControl: &cacheControl{Type: "ephemeral"}}}
}

type messageParam struct {
	Role    string `json:"role"`
	Content string `json:"content"`
}

type messagesResponse struct {
	StopReason string `json:"stop_reason"`
	Content    []struct {
		Type string `json:"type"`
		Text string `json:"text"`
	} `json:"content"`
}

func (decoded messagesResponse) text() string {
	var builder strings.Builder
	for _, block := range decoded.Content {
		if block.Type == "text" {
			builder.WriteString(block.Text)
		}
	}
	return builder.String()
}

// rewriteOutput is the strict JSON shape the prompt asks Claude to return.
type rewriteOutput struct {
	Topic          string          `json:"topic"`
	Headline       string          `json:"headline"`
	Dek            string          `json:"dek"`
	Sentiment      string          `json:"sentiment"`
	SentimentLabel string          `json:"sentiment_label"`
	Sections       []outputSection `json:"sections"`
}

// outputSection is one section of the body: an optional head over its
// paragraphs.
type outputSection struct {
	Heading    string   `json:"heading"`
	Paragraphs []string `json:"paragraphs"`
}

func (rewriter *AnthropicRewriter) Rewrite(ctx context.Context, item FeedItem) (RewrittenArticle, error) {
	prompt := buildRewritePrompt(item)

	body, err := json.Marshal(messagesRequest{
		Model:     rewriter.model,
		MaxTokens: rewriteMaxTokens,
		System:    voiceSystemBlocks(),
		Messages:  []messageParam{{Role: "user", Content: prompt}},
	})
	if err != nil {
		return RewrittenArticle{}, fmt.Errorf("encode rewrite request: %w", err)
	}

	request, err := http.NewRequestWithContext(ctx, http.MethodPost, rewriter.endpoint, bytes.NewReader(body))
	if err != nil {
		return RewrittenArticle{}, fmt.Errorf("build rewrite request: %w", err)
	}
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("x-api-key", rewriter.apiKey)
	request.Header.Set("anthropic-version", anthropicVersion)
	if rewriter.workspaceID != "" {
		request.Header.Set("anthropic-workspace-id", rewriter.workspaceID)
	}

	response, err := rewriter.httpClient.Do(request)
	if err != nil {
		return RewrittenArticle{}, fmt.Errorf("send rewrite request: %w", err)
	}
	defer response.Body.Close()

	if response.StatusCode >= 300 {
		responseBody, _ := io.ReadAll(io.LimitReader(response.Body, 4096))
		return RewrittenArticle{}, fmt.Errorf("rewrite request failed with status %d: %s", response.StatusCode, responseBody)
	}

	var decoded messagesResponse
	if err := json.NewDecoder(response.Body).Decode(&decoded); err != nil {
		return RewrittenArticle{}, fmt.Errorf("decode rewrite response: %w", err)
	}
	if decoded.StopReason == "max_tokens" {
		return RewrittenArticle{}, fmt.Errorf("rewrite ran past %d output tokens", rewriteMaxTokens)
	}
	if decoded.StopReason == "refusal" {
		return RewrittenArticle{}, errors.New("model declined to rewrite this item")
	}
	text := decoded.text()
	if strings.TrimSpace(text) == "" {
		return RewrittenArticle{}, errors.New("rewrite response had no text")
	}

	output, err := parseRewriteOutput(text)
	if err != nil {
		return RewrittenArticle{}, fmt.Errorf("parse rewrite output: %w", err)
	}

	return RewrittenArticle{
		Topic:          output.Topic,
		Headline:       output.Headline,
		Dek:            output.Dek,
		Sentiment:      output.Sentiment,
		SentimentLabel: output.SentimentLabel,
		Body:           bodyFromSections(output.Sections),
	}, nil
}

// bodyFromSections flattens the model's sections into blocks, dropping
// blanks and capping length so a runaway response can't overflow the row.
func bodyFromSections(sections []outputSection) []Block {
	var blocks []Block
	add := func(block Block) bool {
		if len(blocks) >= maxBodyBlocks {
			return false
		}
		blocks = append(blocks, block)
		return true
	}
	for _, section := range sections {
		if heading := clip(strings.TrimSpace(section.Heading), 120); heading != "" {
			if !add(Block{Heading: heading}) {
				break
			}
		}
		for _, paragraph := range section.Paragraphs {
			if text := clip(strings.TrimSpace(paragraph), maxBlockChars); text != "" {
				if !add(Block{Text: text}) {
					break
				}
			}
		}
	}
	// A body that is only headings says nothing.
	for _, block := range blocks {
		if block.Text != "" {
			return blocks
		}
	}
	return nil
}

func clip(text string, limit int) string {
	runes := []rune(text)
	if len(runes) <= limit {
		return text
	}
	return strings.TrimSpace(string(runes[:limit]))
}

func buildRewritePrompt(item FeedItem) string {
	var topics []string
	for topic := range Topics {
		topics = append(topics, topic)
	}

	return fmt.Sprintf(`Rewrite the news item below as a short RealTalk news brief, written the way
David would write it (see the style guide and examples). It is published
under the byline "RealTalk Staff", not David's name, so it must read as
David's writing without David appearing in it:
- No "I", "my", or "in my experience", and never mention David or his book.
- No personal stories, made-up investors, or alliterative characters.
- No hypothetical numbers or worked math. Any paragraph containing a number
  the source doesn't contain is deleted before publishing.
- Credit facts and opinions to the source outlet or the people it names
  ("according to...", "said...").

What makes it David: plain, confident sentences of about 15 to 25 words with
a few short punchy ones mixed in, no undefined jargon, one of his everyday
comparisons where it fits, and his judgement. Look at the news from the side
of a buy-and-hold landlord who buys under market value, rehabs, rents and
refinances. If the news cuts against his beliefs (deals that don't pencil,
risk pushed onto someone else), say so plainly and fairly.

Rewrite the source as a genuinely new piece of writing - do not closely
paraphrase or lift its sentence structure. Do not invent facts that aren't
in the source.

Source outlet: %s
Source title: %s
Source summary: %s

Classify it into exactly one of these topics: %s.
Judge its sentiment for real estate investors/landlords: "up" if it's good
news for them, "down" if it's bad news, or "" if neutral/mixed. Give a short
sentiment_label (two or three words, e.g. "Bullish for hosts" or "New
restriction").

Respond with ONLY a single JSON object, no markdown fences, no commentary,
in exactly this shape:
{"topic": "...", "headline": "...", "dek": "...", "sentiment": "...", "sentiment_label": "...", "sections": [{"heading": "...", "paragraphs": ["..."]}]}

headline: a short, specific headline in RealTalk's voice (under 90 characters).
dek: one or two sentences expanding on the headline.
sections: the story body, 150 to 350 words in all. The first section has an
empty heading and one or two paragraphs saying what happened, using only
facts from the source. Then one or two sections with a short plain heading
(two to five words, e.g. "What it means for landlords") on why it matters to
buy-and-hold investors. Those may reason about the source's facts but must
not add numbers, names, dates or quotes the source doesn't contain. If the
source is too thin for that, write just the first section. No hype, and no
advice to buy or sell a specific property, stock, or market.`,
		item.SourceOutlet, item.Title, item.Summary, strings.Join(topics, ", "))
}

// parseRewriteOutput decodes Claude's JSON response, defensively stripping
// markdown code fences in case the model wraps its output despite being
// asked not to.
func parseRewriteOutput(text string) (rewriteOutput, error) {
	text = strings.TrimSpace(text)
	text = strings.TrimPrefix(text, "```json")
	text = strings.TrimPrefix(text, "```")
	text = strings.TrimSuffix(text, "```")
	text = strings.TrimSpace(text)

	var output rewriteOutput
	if err := json.Unmarshal([]byte(text), &output); err != nil {
		return rewriteOutput{}, fmt.Errorf("invalid JSON: %w", err)
	}
	if output.Headline == "" || output.Dek == "" {
		return rewriteOutput{}, errors.New("rewrite output is missing headline or dek")
	}
	if !Topics[output.Topic] {
		output.Topic = "Investing"
	}
	if output.Sentiment != "up" && output.Sentiment != "down" {
		output.Sentiment = ""
	}
	return output, nil
}
