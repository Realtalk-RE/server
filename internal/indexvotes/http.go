package indexvotes

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

const maxRequestBytes = 1 << 10

type UseCases interface {
	Tallies(ctx context.Context, viewer uuid.UUID) (map[Scope]Tally, error)
	Vote(ctx context.Context, actor uuid.UUID, scope Scope, answer Answer) (map[Scope]Tally, error)
	Unvote(ctx context.Context, actor uuid.UUID, scope Scope) (map[Scope]Tally, error)
}

type HTTPHandler struct{ votes UseCases }

func NewHTTPHandler(votes UseCases) *HTTPHandler { return &HTTPHandler{votes: votes} }

func (handler *HTTPHandler) PublicRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/index-votes", handler.List)
}

func (handler *HTTPHandler) Routes(mux *http.ServeMux) {
	mux.HandleFunc("PUT /api/v1/index-votes/{scope}", handler.Vote)
	mux.HandleFunc("DELETE /api/v1/index-votes/{scope}", handler.Unvote)
}

type tallyView struct {
	Buy  int    `json:"buy"`
	Rent int    `json:"rent"`
	Mine Answer `json:"mine"`
}

func toScopesView(tallies map[Scope]Tally) map[string]tallyView {
	view := make(map[string]tallyView, len(tallies))
	for scope, tally := range tallies {
		view[string(scope)] = tallyView{Buy: tally.Buy, Rent: tally.Rent, Mine: tally.Mine}
	}
	return view
}

func (handler *HTTPHandler) List(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	tallies, err := handler.votes.Tallies(r.Context(), viewer)
	writeScopes(w, "list index votes", tallies, err)
}

func (handler *HTTPHandler) Vote(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	var request struct {
		Answer Answer `json:"answer"`
	}
	if !decodeJSON(w, r, &request) {
		return
	}
	tallies, err := handler.votes.Vote(r.Context(), actor, Scope(r.PathValue("scope")), request.Answer)
	writeScopes(w, "vote on index", tallies, err)
}

func (handler *HTTPHandler) Unvote(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	tallies, err := handler.votes.Unvote(r.Context(), actor, Scope(r.PathValue("scope")))
	writeScopes(w, "unvote on index", tallies, err)
}

func writeScopes(w http.ResponseWriter, action string, tallies map[Scope]Tally, err error) {
	if errors.Is(err, ErrInvalid) {
		writeError(w, http.StatusBadRequest, err.Error())
		return
	}
	if err != nil {
		slog.Error("Index vote request failed", "action", action, "error", err)
		writeError(w, http.StatusInternalServerError, "something went wrong")
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"scopes": toScopesView(tallies)})
}

func requireActor(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	actor, ok := accounts.UserID(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
	}
	return actor, ok
}

func decodeJSON(w http.ResponseWriter, r *http.Request, target any) bool {
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, maxRequestBytes))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(target); err != nil {
		writeError(w, http.StatusBadRequest, "invalid JSON request")
		return false
	}
	if err := decoder.Decode(&struct{}{}); err != io.EOF {
		writeError(w, http.StatusBadRequest, "request body must contain one JSON object")
		return false
	}
	return true
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}

func writeError(w http.ResponseWriter, status int, message string) {
	writeJSON(w, status, map[string]string{"error": message})
}
