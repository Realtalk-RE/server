package editormcp

import (
	"context"
	"encoding/json"
	"errors"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
	"github.com/modelcontextprotocol/go-sdk/mcp"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
	"github.com/BetterGuests/BetterGuests-Server/internal/auth"
)

type fakeVerifier map[string]string

func (tokens fakeVerifier) VerifyAccessToken(_ context.Context, token string) (auth.OAuthIdentity, error) {
	clerkUserID, ok := tokens[token]
	if !ok {
		return auth.OAuthIdentity{}, auth.ErrInvalidAccessToken
	}
	return auth.OAuthIdentity{ClerkUserID: clerkUserID, ExpiresAt: time.Now().Add(time.Hour)}, nil
}

type fakeEditors map[string]bool

func (editors fakeEditors) Allowed(ctx context.Context) bool {
	clerkUserID, ok := accounts.ClerkUserID(ctx)
	if !ok {
		return false
	}
	accountID, ok := accounts.UserID(ctx)
	return ok && accountID == accounts.DeterministicID(clerkUserID) && editors[clerkUserID]
}

type fakeEditorial struct {
	article articles.Article
	authors []articles.EditAuthor
	status  articles.Status
}

func (fake *fakeEditorial) List(context.Context, articles.Status, int) ([]articles.Article, error) {
	return []articles.Article{fake.article}, nil
}

func (fake *fakeEditorial) Get(_ context.Context, id uuid.UUID) (articles.Article, error) {
	if id != fake.article.ID {
		return articles.Article{}, articles.ErrArticleNotFound
	}
	return fake.article, nil
}

func (fake *fakeEditorial) Edit(_ context.Context, id uuid.UUID, edit articles.ArticleEdit, author articles.EditAuthor) (articles.Article, error) {
	if id != fake.article.ID {
		return articles.Article{}, articles.ErrArticleNotFound
	}
	clean, err := articles.CleanEdit(edit)
	if err != nil {
		return articles.Article{}, err
	}
	fake.authors = append(fake.authors, author)
	fake.article.Topic, fake.article.Headline, fake.article.Dek, fake.article.Body = clean.Topic, clean.Headline, clean.Dek, clean.Body
	return fake.article, nil
}

func (fake *fakeEditorial) SetStatus(_ context.Context, _ uuid.UUID, status articles.Status) error {
	fake.status = status
	return nil
}

func (fake *fakeEditorial) Revisions(context.Context, uuid.UUID, int) ([]articles.Revision, error) {
	return nil, nil
}

func (fake *fakeEditorial) Restore(context.Context, uuid.UUID, uuid.UUID, articles.EditAuthor) (articles.Article, error) {
	return articles.Article{}, errors.New("database exploded")
}

type bearer struct {
	token string
	next  http.RoundTripper
}

func (b bearer) RoundTrip(r *http.Request) (*http.Response, error) {
	r = r.Clone(r.Context())
	r.Header.Set("Authorization", "Bearer "+b.token)
	return b.next.RoundTrip(r)
}

const testResource = "https://api.example.com/mcp"

func newTestServer(t *testing.T, editorial *fakeEditorial) *httptest.Server {
	t.Helper()
	handler := NewHTTPHandler(
		Config{ResourceURL: testResource, AuthorizationServer: "https://clerk.example.com", SiteURL: "https://www.example.com"},
		NewArticleToolsService(editorial, "https://www.example.com"),
		fakeVerifier{"editor-token": "user_editor", "reader-token": "user_reader"},
		fakeEditors{"user_editor": true},
	)
	mux := http.NewServeMux()
	mux.HandleFunc("/mcp", handler.ServeMCP)
	mux.HandleFunc("/.well-known/oauth-protected-resource/mcp", handler.ProtectedResource)
	server := httptest.NewServer(mux)
	t.Cleanup(server.Close)
	return server
}

func connect(t *testing.T, server *httptest.Server, token string) *mcp.ClientSession {
	t.Helper()
	client := mcp.NewClient(&mcp.Implementation{Name: "test", Version: "1"}, nil)
	session, err := client.Connect(context.Background(), &mcp.StreamableClientTransport{
		Endpoint:   server.URL + "/mcp",
		HTTPClient: &http.Client{Transport: bearer{token: token, next: http.DefaultTransport}},
	}, nil)
	if err != nil {
		t.Fatalf("connect: %v", err)
	}
	t.Cleanup(func() { _ = session.Close() })
	return session
}

func initializeRequest(t *testing.T, server *httptest.Server, token string) *http.Response {
	t.Helper()
	body := `{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}`
	request, _ := http.NewRequest(http.MethodPost, server.URL+"/mcp", strings.NewReader(body))
	request.Header.Set("Content-Type", "application/json")
	request.Header.Set("Accept", "application/json, text/event-stream")
	if token != "" {
		request.Header.Set("Authorization", "Bearer "+token)
	}
	response, err := http.DefaultClient.Do(request)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { _ = response.Body.Close() })
	return response
}

func TestMCPWithoutSignInPointsToTheAuthorizationServer(t *testing.T) {
	server := newTestServer(t, &fakeEditorial{})

	for _, token := range []string{"", "forged-token"} {
		response := initializeRequest(t, server, token)
		if response.StatusCode != http.StatusUnauthorized {
			t.Fatalf("token %q: status = %d, want 401", token, response.StatusCode)
		}
		if got := response.Header.Get("WWW-Authenticate"); !strings.Contains(got, `resource_metadata="https://api.example.com/.well-known/oauth-protected-resource/mcp"`) {
			t.Fatalf("WWW-Authenticate = %q", got)
		}
	}

	metadata, err := http.Get(server.URL + "/.well-known/oauth-protected-resource/mcp")
	if err != nil {
		t.Fatal(err)
	}
	defer func() { _ = metadata.Body.Close() }()
	var document struct {
		Resource             string   `json:"resource"`
		AuthorizationServers []string `json:"authorization_servers"`
	}
	if err := json.NewDecoder(metadata.Body).Decode(&document); err != nil {
		t.Fatal(err)
	}
	if document.Resource != testResource || !slices.Equal(document.AuthorizationServers, []string{"https://clerk.example.com"}) {
		t.Fatalf("metadata = %+v", document)
	}
}

func TestMCPRefusesSignedInNonEditors(t *testing.T) {
	server := newTestServer(t, &fakeEditorial{})
	if response := initializeRequest(t, server, "reader-token"); response.StatusCode != http.StatusForbidden {
		t.Fatalf("status = %d, want 403", response.StatusCode)
	}
}

func TestMCPEditorEditsAnArticle(t *testing.T) {
	article := articles.Article{
		ID:          uuid.New(),
		Topic:       "Local",
		Headline:    "Old headline",
		Dek:         "Old dek",
		Body:        []articles.Section{{Layout: articles.LayoutStack, Parts: []articles.Block{{Text: "First paragraph."}}}},
		Status:      articles.StatusPublished,
		SourceURL:   "https://source.example.com/story",
		PublishedAt: time.Date(2026, 11, 1, 0, 0, 0, 0, time.UTC),
	}
	editorial := &fakeEditorial{article: article}
	session := connect(t, newTestServer(t, editorial), "editor-token")
	ctx := context.Background()

	listed, err := session.ListTools(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, tool := range listed.Tools {
		names = append(names, tool.Name)
	}
	slices.Sort(names)
	want := []string{"get_article", "get_writing_guide", "list_article_revisions", "list_articles", "restore_article_revision", "set_article_status", "update_article", "whoami"}
	if !slices.Equal(names, want) {
		t.Fatalf("tools = %v", names)
	}

	result, err := session.CallTool(ctx, &mcp.CallToolParams{
		Name: "update_article",
		Arguments: map[string]any{
			"article":  "https://www.example.com/news/old-headline-" + article.ID.String(),
			"headline": "  Rates fall   again ",
		},
	})
	if err != nil || result.IsError {
		t.Fatalf("update_article: %v %+v", err, result)
	}
	var updated ArticleOutput
	encoded, _ := json.Marshal(result.StructuredContent)
	if err := json.Unmarshal(encoded, &updated); err != nil {
		t.Fatal(err)
	}
	if updated.Article.Headline != "Rates fall again" || updated.Article.Dek != "Old dek" || len(updated.Article.Body) != 1 {
		t.Fatalf("updated = %+v", updated.Article)
	}
	if updated.Article.URL != "https://www.example.com/news/rates-fall-again-"+article.ID.String() {
		t.Fatalf("url = %s", updated.Article.URL)
	}
	if !strings.Contains(updated.Note, "readers see the new version now") {
		t.Fatalf("note = %q", updated.Note)
	}
	if len(editorial.authors) != 1 || editorial.authors[0] != (articles.EditAuthor{ClerkUserID: "user_editor", Via: articles.EditedByClaude}) {
		t.Fatalf("authors = %+v", editorial.authors)
	}

	result, err = session.CallTool(ctx, &mcp.CallToolParams{
		Name:      "update_article",
		Arguments: map[string]any{"article": article.ID.String(), "topic": "Weather"},
	})
	if err != nil || !result.IsError || !strings.Contains(textOf(result), "Pick a topic.") {
		t.Fatalf("invalid topic should come back as a tool error naming the fix: %v %s", err, textOf(result))
	}

	result, err = session.CallTool(ctx, &mcp.CallToolParams{
		Name:      "restore_article_revision",
		Arguments: map[string]any{"article": article.ID.String(), "revision_id": uuid.NewString()},
	})
	if err != nil || !result.IsError || strings.Contains(textOf(result), "database exploded") {
		t.Fatalf("internal errors must not reach the client: %v %s", err, textOf(result))
	}
}

func textOf(result *mcp.CallToolResult) string {
	var parts []string
	for _, content := range result.Content {
		if text, ok := content.(*mcp.TextContent); ok {
			parts = append(parts, text.Text)
		}
	}
	return strings.Join(parts, " ")
}
