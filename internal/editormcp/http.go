package editormcp

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"

	mcpauth "github.com/modelcontextprotocol/go-sdk/auth"
	"github.com/modelcontextprotocol/go-sdk/mcp"
	"github.com/modelcontextprotocol/go-sdk/oauthex"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/BetterGuests/BetterGuests-Server/internal/articles"
	"github.com/BetterGuests/BetterGuests-Server/internal/auth"
)

const (
	serverName    = "realtalk-newsroom"
	serverVersion = "1.0.0"
)

type HTTPHandler struct {
	mcp      http.Handler
	metadata http.Handler
}

func NewHTTPHandler(config Config, tools *ArticleToolsService, verifier AccessTokenVerifier, editors EditorCheck) *HTTPHandler {
	server := NewServer(tools)
	streamable := mcp.NewStreamableHTTPHandler(func(*http.Request) *mcp.Server { return server }, &mcp.StreamableHTTPOptions{
		Stateless:    true,
		JSONResponse: true,
	})
	requireToken := mcpauth.RequireBearerToken(tokenVerifier(verifier), &mcpauth.RequireBearerTokenOptions{
		ResourceMetadataURL:    ResourceMetadataURL(config.ResourceURL),
		AllowMissingExpiration: true,
	})
	return &HTTPHandler{
		mcp: requireToken(requireEditor(editors, streamable)),
		metadata: mcpauth.ProtectedResourceMetadataHandler(&oauthex.ProtectedResourceMetadata{
			Resource:               config.ResourceURL,
			AuthorizationServers:   []string{config.AuthorizationServer},
			BearerMethodsSupported: []string{"header"},
			ResourceName:           "RealTalk newsroom",
		}),
	}
}

func ResourceMetadataURL(resourceURL string) string {
	return wellKnownURL(resourceURL)
}

func (handler *HTTPHandler) ServeMCP(w http.ResponseWriter, r *http.Request) {
	handler.mcp.ServeHTTP(w, r)
}

func (handler *HTTPHandler) ProtectedResource(w http.ResponseWriter, r *http.Request) {
	handler.metadata.ServeHTTP(w, r)
}

func tokenVerifier(verifier AccessTokenVerifier) mcpauth.TokenVerifier {
	return func(ctx context.Context, token string, _ *http.Request) (*mcpauth.TokenInfo, error) {
		identity, err := verifier.VerifyAccessToken(ctx, token)
		if errors.Is(err, auth.ErrInvalidAccessToken) {
			return nil, fmt.Errorf("%w: sign in to RealTalk again", mcpauth.ErrInvalidToken)
		}
		if err != nil {
			slog.Error("Verify MCP access token", "error", err)
			return nil, errors.New("could not check this sign-in")
		}
		return &mcpauth.TokenInfo{
			UserID:     identity.ClerkUserID,
			Scopes:     identity.Scopes,
			Expiration: identity.ExpiresAt,
		}, nil
	}
}

func editorContext(ctx context.Context, clerkUserID string) context.Context {
	return accounts.WithClerkUserID(accounts.WithUserID(ctx, accounts.DeterministicID(clerkUserID)), clerkUserID)
}

func requireEditor(editors EditorCheck, next http.Handler) http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		info := mcpauth.TokenInfoFromContext(r.Context())
		if info == nil || info.UserID == "" || !editors.Allowed(editorContext(r.Context(), info.UserID)) {
			w.Header().Set("Content-Type", "application/json")
			w.WriteHeader(http.StatusForbidden)
			_ = json.NewEncoder(w).Encode(map[string]string{"error": "this account isn't a RealTalk editor"})
			return
		}
		next.ServeHTTP(w, r)
	})
}

func authorOf(request *mcp.CallToolRequest) articles.EditAuthor {
	author := articles.EditAuthor{Via: articles.EditedByClaude}
	if request != nil && request.Extra != nil && request.Extra.TokenInfo != nil {
		author.ClerkUserID = request.Extra.TokenInfo.UserID
	}
	return author
}

func tool[In, Out any](name string, call func(context.Context, *mcp.CallToolRequest, In) (Out, error)) mcp.ToolHandlerFor[In, Out] {
	return func(ctx context.Context, request *mcp.CallToolRequest, input In) (*mcp.CallToolResult, Out, error) {
		out, err := call(ctx, request, input)
		if err != nil {
			shown := UserFacingError(err)
			if shown.Error() != err.Error() {
				slog.Error("MCP tool failed", "tool", name, "error", err)
			}
			var zero Out
			return nil, zero, shown
		}
		return nil, out, nil
	}
}

func readOnly(title string) *mcp.ToolAnnotations {
	return &mcp.ToolAnnotations{Title: title, ReadOnlyHint: true}
}

func writes(title string, destructive bool) *mcp.ToolAnnotations {
	return &mcp.ToolAnnotations{Title: title, DestructiveHint: &destructive}
}

func NewServer(tools *ArticleToolsService) *mcp.Server {
	server := mcp.NewServer(&mcp.Implementation{Name: serverName, Version: serverVersion}, &mcp.ServerOptions{
		Instructions: ServerInstructions,
	})

	mcp.AddTool(server, &mcp.Tool{
		Name:        "whoami",
		Description: "Says which RealTalk account this connection is signed in as, and whether it may edit articles.",
		Annotations: readOnly("Who am I"),
	}, tool("whoami", func(_ context.Context, request *mcp.CallToolRequest, _ WhoAmIInput) (WhoAmIOutput, error) {
		return WhoAmIOutput{ClerkUserID: authorOf(request).ClerkUserID, Editor: true}, nil
	}))

	mcp.AddTool(server, &mcp.Tool{
		Name:        "get_writing_guide",
		Description: "RealTalk's house style for articles: voice, facts, length, shape and topics. Read it before writing or editing.",
		Annotations: readOnly("Writing guide"),
	}, tool("get_writing_guide", func(context.Context, *mcp.CallToolRequest, WritingGuideInput) (WritingGuideOutput, error) {
		return tools.Guide(), nil
	}))

	mcp.AddTool(server, &mcp.Tool{
		Name:        "list_articles",
		Description: "Lists articles newest first: published ones by default, or the pending_review queue, or rejected ones.",
		Annotations: readOnly("List articles"),
	}, tool("list_articles", func(ctx context.Context, _ *mcp.CallToolRequest, input ListArticlesInput) (ListArticlesOutput, error) {
		return tools.List(ctx, input)
	}))

	mcp.AddTool(server, &mcp.Tool{
		Name:        "get_article",
		Description: "Gets one article in full (headline, summary, body, topic, status, source) by its id, slug or site link.",
		Annotations: readOnly("Get article"),
	}, tool("get_article", func(ctx context.Context, _ *mcp.CallToolRequest, input ArticleRef) (ArticleOutput, error) {
		return tools.Get(ctx, input)
	}))

	mcp.AddTool(server, &mcp.Tool{
		Name:        "update_article",
		Description: "Changes an article's headline, summary (dek), topic or body. Fields left out stay as they are; body replaces the whole story. A published article changes for readers immediately. The previous version is kept as a revision.",
		Annotations: writes("Update article", false),
	}, tool("update_article", func(ctx context.Context, request *mcp.CallToolRequest, input UpdateArticleInput) (ArticleOutput, error) {
		return tools.Update(ctx, input, authorOf(request))
	}))

	mcp.AddTool(server, &mcp.Tool{
		Name:        "set_article_status",
		Description: "Publishes an article, rejects it, or moves it back to the pending_review queue. Only do this when the person asked for it.",
		Annotations: writes("Set article status", true),
	}, tool("set_article_status", func(ctx context.Context, _ *mcp.CallToolRequest, input SetStatusInput) (SetStatusOutput, error) {
		return tools.SetStatus(ctx, input)
	}))

	mcp.AddTool(server, &mcp.Tool{
		Name:        "list_article_revisions",
		Description: "Lists an article's earlier versions, newest first. Each save keeps the words from before it.",
		Annotations: readOnly("List revisions"),
	}, tool("list_article_revisions", func(ctx context.Context, _ *mcp.CallToolRequest, input ListRevisionsInput) (ListRevisionsOutput, error) {
		return tools.Revisions(ctx, input)
	}))

	mcp.AddTool(server, &mcp.Tool{
		Name:        "restore_article_revision",
		Description: "Puts an earlier version of an article back. The version being replaced is kept as a revision too, so this can be undone.",
		Annotations: writes("Restore revision", false),
	}, tool("restore_article_revision", func(ctx context.Context, request *mcp.CallToolRequest, input RestoreRevisionInput) (ArticleOutput, error) {
		return tools.Restore(ctx, input, authorOf(request))
	}))

	return server
}
