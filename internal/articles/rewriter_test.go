package articles

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func TestConfigFromLookupRequiresAPIKey(t *testing.T) {
	tests := []struct {
		name      string
		values    map[string]string
		wantErr   bool
		wantModel string
	}{
		{name: "missing key", values: map[string]string{}, wantErr: true},
		{name: "default model", values: map[string]string{"ANTHROPIC_API_KEY": "key"}, wantModel: defaultAnthropicModel},
		{
			name:      "custom model",
			values:    map[string]string{"ANTHROPIC_API_KEY": "key", "ANTHROPIC_MODEL": "claude-haiku-4-5"},
			wantModel: "claude-haiku-4-5",
		},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			cfg, err := configFromLookup(func(key string) string { return test.values[key] })
			if test.wantErr {
				if err == nil {
					t.Fatal("expected an error")
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if cfg.AnthropicModel != test.wantModel {
				t.Fatalf("expected model %q, got %q", test.wantModel, cfg.AnthropicModel)
			}
		})
	}
}

func TestAnthropicRewriterSendsExpectedRequestAndParsesResponse(t *testing.T) {
	var gotKey, gotVersion string
	var gotModel string

	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		gotKey = r.Header.Get("x-api-key")
		gotVersion = r.Header.Get("anthropic-version")

		var req messagesRequest
		_ = json.NewDecoder(r.Body).Decode(&req)
		gotModel = req.Model

		_ = json.NewEncoder(w).Encode(messagesResponse{
			Content: []struct {
				Type string `json:"type"`
				Text string `json:"text"`
			}{{Type: "text", Text: `{"topic": "Policy", "headline": "Airbnb tightens host rules", "dek": "New policy raises the bar for hosts.", "sentiment": "down", "sentiment_label": "New restriction"}`}},
		})
	}))
	defer server.Close()

	rewriter := NewAnthropicRewriter(Config{AnthropicAPIKey: "sk-test", AnthropicModel: "claude-sonnet-5"})
	rewriter.endpoint = server.URL

	result, err := rewriter.Rewrite(context.Background(), FeedItem{
		SourceURL:    "https://example.test/a",
		SourceOutlet: "Example Outlet",
		Title:        "Airbnb changes host policy",
		Summary:      "Airbnb announced new restrictions for hosts.",
	})
	if err != nil {
		t.Fatal(err)
	}

	if gotKey != "sk-test" {
		t.Fatalf("unexpected x-api-key header: %q", gotKey)
	}
	if gotVersion != anthropicVersion {
		t.Fatalf("unexpected anthropic-version header: %q", gotVersion)
	}
	if gotModel != "claude-sonnet-5" {
		t.Fatalf("unexpected model in request: %q", gotModel)
	}
	if result.Topic != "Policy" || result.Sentiment != "down" {
		t.Fatalf("unexpected rewrite result: %+v", result)
	}
}

func TestAnthropicRewriterReturnsErrorOnFailureStatus(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.WriteHeader(http.StatusUnauthorized)
	}))
	defer server.Close()

	rewriter := NewAnthropicRewriter(Config{AnthropicAPIKey: "sk-test", AnthropicModel: "claude-sonnet-5"})
	rewriter.endpoint = server.URL

	if _, err := rewriter.Rewrite(context.Background(), FeedItem{Title: "x"}); err == nil {
		t.Fatal("expected an error for a non-2xx response")
	}
}

func TestParseRewriteOutput(t *testing.T) {
	tests := []struct {
		name      string
		text      string
		wantErr   bool
		wantTopic string
		wantSent  string
	}{
		{
			name:      "plain json",
			text:      `{"topic": "Market", "headline": "h", "dek": "d", "sentiment": "up", "sentiment_label": "s"}`,
			wantTopic: "Market",
			wantSent:  "up",
		},
		{
			name:      "fenced json",
			text:      "```json\n{\"topic\": \"Rates\", \"headline\": \"h\", \"dek\": \"d\", \"sentiment\": \"down\", \"sentiment_label\": \"s\"}\n```",
			wantTopic: "Rates",
			wantSent:  "down",
		},
		{
			name:      "unknown topic falls back to Investing",
			text:      `{"topic": "Weather", "headline": "h", "dek": "d", "sentiment": "", "sentiment_label": ""}`,
			wantTopic: "Investing",
			wantSent:  "",
		},
		{
			name:      "invalid sentiment is cleared",
			text:      `{"topic": "Local", "headline": "h", "dek": "d", "sentiment": "sideways", "sentiment_label": ""}`,
			wantTopic: "Local",
			wantSent:  "",
		},
		{
			name:    "missing headline is an error",
			text:    `{"topic": "Local", "headline": "", "dek": "d", "sentiment": "", "sentiment_label": ""}`,
			wantErr: true,
		},
		{
			name:    "not json is an error",
			text:    "not json at all",
			wantErr: true,
		},
	}

	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			output, err := parseRewriteOutput(test.text)
			if test.wantErr {
				if err == nil {
					t.Fatal("expected an error")
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if output.Topic != test.wantTopic {
				t.Fatalf("expected topic %q, got %q", test.wantTopic, output.Topic)
			}
			if output.Sentiment != test.wantSent {
				t.Fatalf("expected sentiment %q, got %q", test.wantSent, output.Sentiment)
			}
		})
	}
}

func TestAnthropicRewriterSendsDavidVoiceAsCachedSystemPrompt(t *testing.T) {
	var got messagesRequest
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_ = json.NewDecoder(r.Body).Decode(&got)
		_ = json.NewEncoder(w).Encode(messagesResponse{
			Content: []struct {
				Type string `json:"type"`
				Text string `json:"text"`
			}{{Type: "text", Text: `{"topic": "Rates", "headline": "h", "dek": "d", "sentiment": "", "sentiment_label": ""}`}},
		})
	}))
	defer server.Close()

	rewriter := NewAnthropicRewriter(Config{AnthropicAPIKey: "sk-test", AnthropicModel: "claude-sonnet-5"})
	rewriter.endpoint = server.URL
	if _, err := rewriter.Rewrite(context.Background(), FeedItem{Title: "Rates fall", Summary: "Lenders cut rates."}); err != nil {
		t.Fatal(err)
	}

	if len(got.System) != 1 || got.System[0].Text != davidVoice {
		t.Fatalf("expected David's voice as the only system block, got %d blocks", len(got.System))
	}
	if got.System[0].CacheControl == nil || got.System[0].CacheControl.Type != "ephemeral" {
		t.Fatal("expected the voice system block to be cached")
	}
}

func TestDavidVoiceIsEmbedded(t *testing.T) {
	if !strings.Contains(davidVoice, "<style_guide>") || !strings.Contains(davidVoice, "<examples>") {
		t.Fatal("david_voice.md is missing its style guide or examples")
	}
}

func TestRewritePromptKeepsDavidOutOfTheByline(t *testing.T) {
	prompt := buildRewritePrompt(FeedItem{SourceOutlet: "Bisnow", Title: "t", Summary: "s"})
	for _, want := range []string{`byline "RealTalk Staff"`, `No "I"`, "never mention David", "No hypothetical numbers"} {
		if !strings.Contains(prompt, want) {
			t.Fatalf("rewrite prompt is missing %q", want)
		}
	}
}

func TestAnthropicRewriterRejectsTruncatedOutput(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(`{"stop_reason": "max_tokens", "content": [{"type": "text", "text": "{\"topic\": \"Ra"}]}`))
	}))
	defer server.Close()

	rewriter := NewAnthropicRewriter(Config{AnthropicAPIKey: "sk-test", AnthropicModel: "claude-sonnet-5"})
	rewriter.endpoint = server.URL
	_, err := rewriter.Rewrite(context.Background(), FeedItem{Title: "x"})
	if err == nil || !strings.Contains(err.Error(), "output tokens") {
		t.Fatalf("expected a truncation error, got %v", err)
	}
}

func TestAnthropicRewriterSkipsNonTextBlocks(t *testing.T) {
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		_, _ = w.Write([]byte(`{"stop_reason": "end_turn", "content": [{"type": "thinking", "text": ""}, {"type": "text", "text": "{\"topic\": \"Rates\", \"headline\": \"h\", \"dek\": \"d\", \"sentiment\": \"up\", \"sentiment_label\": \"s\"}"}]}`))
	}))
	defer server.Close()

	rewriter := NewAnthropicRewriter(Config{AnthropicAPIKey: "sk-test", AnthropicModel: "claude-sonnet-5"})
	rewriter.endpoint = server.URL
	out, err := rewriter.Rewrite(context.Background(), FeedItem{Title: "x"})
	if err != nil || out.Topic != "Rates" {
		t.Fatalf("expected the text block to be parsed, got %+v, %v", out, err)
	}
}
