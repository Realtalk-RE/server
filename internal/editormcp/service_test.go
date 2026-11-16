package editormcp

import (
	"errors"
	"testing"

	"github.com/google/uuid"

	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
)

func TestParseArticleRefAcceptsIDSlugOrLink(t *testing.T) {
	id := uuid.MustParse("6f1d7a52-3c8e-4f0e-9a51-2b7d9c0e1a44")
	tests := []struct {
		ref     string
		wantErr bool
	}{
		{ref: id.String()},
		{ref: "  " + id.String() + "  "},
		{ref: "rates-fall-again-" + id.String()},
		{ref: "https://www.realtalkrealestate.com/news/rates-fall-again-" + id.String()},
		{ref: "https://www.realtalkrealestate.com/news/rates-fall-again-" + id.String() + "/"},
		{ref: "/news/rates-fall-again-" + id.String()},
		{ref: "", wantErr: true},
		{ref: "rates-fall-again", wantErr: true},
		{ref: "https://www.realtalkrealestate.com/news", wantErr: true},
	}
	for _, test := range tests {
		got, err := ParseArticleRef(test.ref)
		if test.wantErr {
			if !errors.Is(err, ErrNoArticleRef) {
				t.Errorf("%q: err = %v, want ErrNoArticleRef", test.ref, err)
			}
			continue
		}
		if err != nil || got != id {
			t.Errorf("%q: got %s, %v", test.ref, got, err)
		}
	}
}

func TestMergeEditKeepsFieldsLeftOut(t *testing.T) {
	current := articles.Article{Topic: "Local", Headline: "Old", Dek: "Old dek", Body: []articles.Section{{Layout: articles.LayoutStack, Parts: []articles.Block{{Text: "Para"}}}}}
	headline := "New"
	merged := MergeEdit(current, UpdateArticleInput{Headline: &headline})
	if merged.Headline != "New" || merged.Topic != "Local" || merged.Dek != "Old dek" || len(merged.Body) != 1 {
		t.Fatalf("merged = %+v", merged)
	}

	empty := []BodySection{}
	cleared := MergeEdit(current, UpdateArticleInput{Body: &empty})
	if len(cleared.Body) != 0 {
		t.Fatalf("an empty body should clear the story, got %+v", cleared.Body)
	}
}

func TestConfigFromEnv(t *testing.T) {
	tests := []struct {
		name    string
		env     map[string]string
		want    Config
		wantErr error
		anyErr  bool
	}{
		{
			name:    "off without an authorization server",
			env:     map[string]string{"BASE_URL": "https://api.example.com/"},
			wantErr: ErrMCPNotConfigured,
		},
		{
			name: "resource defaults to BASE_URL plus /mcp",
			env: map[string]string{
				"MCP_AUTHORIZATION_SERVER": "https://clerk.example.com/",
				"BASE_URL":                 "https://api.example.com/",
				"SITE_URL":                 "https://www.example.com/",
			},
			want: Config{ResourceURL: "https://api.example.com/mcp", AuthorizationServer: "https://clerk.example.com", SiteURL: "https://www.example.com"},
		},
		{
			name: "explicit resource url",
			env: map[string]string{
				"MCP_AUTHORIZATION_SERVER": "https://clerk.example.com",
				"MCP_RESOURCE_URL":         "https://api.example.com/editor/mcp",
			},
			want: Config{ResourceURL: "https://api.example.com/editor/mcp", AuthorizationServer: "https://clerk.example.com"},
		},
		{
			name:   "no public address",
			env:    map[string]string{"MCP_AUTHORIZATION_SERVER": "https://clerk.example.com"},
			anyErr: true,
		},
		{
			name:   "relative authorization server",
			env:    map[string]string{"MCP_AUTHORIZATION_SERVER": "clerk.example.com", "BASE_URL": "https://api.example.com"},
			anyErr: true,
		},
		{
			name:   "resource without a path",
			env:    map[string]string{"MCP_AUTHORIZATION_SERVER": "https://clerk.example.com", "MCP_RESOURCE_URL": "https://api.example.com/"},
			anyErr: true,
		},
	}
	for _, test := range tests {
		t.Run(test.name, func(t *testing.T) {
			got, err := ConfigFromEnv(func(key string) string { return test.env[key] })
			switch {
			case test.wantErr != nil:
				if !errors.Is(err, test.wantErr) {
					t.Fatalf("err = %v, want %v", err, test.wantErr)
				}
			case test.anyErr:
				if err == nil || errors.Is(err, ErrMCPNotConfigured) {
					t.Fatalf("err = %v, want a configuration error", err)
				}
			default:
				if err != nil || got != test.want {
					t.Fatalf("got %+v, %v; want %+v", got, err, test.want)
				}
			}
		})
	}
}

func TestResourceMetadataURLFollowsRFC9728(t *testing.T) {
	if got := ResourceMetadataURL("https://api.example.com/mcp"); got != "https://api.example.com/.well-known/oauth-protected-resource/mcp" {
		t.Fatalf("got %s", got)
	}
}
