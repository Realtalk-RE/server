package dealpolls

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"strconv"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

const maxRequestBytes = 16 << 10

// UseCases is what the deal-poll routes need. Service satisfies it.
type UseCases interface {
	Now() time.Time
	List(ctx context.Context, viewer uuid.UUID, market string, limit int) ([]Poll, error)
	Get(ctx context.Context, viewer, id uuid.UUID) (Poll, error)
	Create(ctx context.Context, actor uuid.UUID, input NewPoll) (Poll, error)
	Delete(ctx context.Context, actor, id uuid.UUID) error
	Vote(ctx context.Context, actor, id uuid.UUID, answer Answer) (Poll, error)
	Unvote(ctx context.Context, actor, id uuid.UUID) (Poll, error)
	SetReason(ctx context.Context, actor, id uuid.UUID, text string) (Poll, error)
}

// HTTPHandler owns the /api/v1/deal-polls routes.
type HTTPHandler struct{ polls UseCases }

// NewHTTPHandler returns a handler backed by polls.
func NewHTTPHandler(polls UseCases) *HTTPHandler { return &HTTPHandler{polls: polls} }

// PublicRoutes registers the reads, mounted behind optional authentication
// so a signed-in viewer also sees their own vote.
func (handler *HTTPHandler) PublicRoutes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/deal-polls", handler.List)
	mux.HandleFunc("GET /api/v1/deal-polls/{id}", handler.Get)
}

// Routes registers the writes, mounted behind required authentication.
func (handler *HTTPHandler) Routes(mux *http.ServeMux) {
	mux.HandleFunc("POST /api/v1/deal-polls", handler.Create)
	mux.HandleFunc("DELETE /api/v1/deal-polls/{id}", handler.Delete)
	mux.HandleFunc("PUT /api/v1/deal-polls/{id}/vote", handler.Vote)
	mux.HandleFunc("DELETE /api/v1/deal-polls/{id}/vote", handler.Unvote)
	mux.HandleFunc("PUT /api/v1/deal-polls/{id}/reason", handler.SetReason)
}

type propertyView struct {
	ListingID     string `json:"listing_id"`
	Image         string `json:"image"`
	ImageAlt      string `json:"image_alt"`
	Price         int    `json:"price"`
	OriginalPrice int    `json:"original_price"`
	Specs         string `json:"specs"`
}

type countsView struct {
	Buy     int `json:"buy"`
	Pass    int `json:"pass"`
	Counter int `json:"counter"`
}

type reasonView struct {
	Handle    string `json:"handle"`
	AvatarURL string `json:"avatar_url"`
	Answer    Answer `json:"answer"`
	Text      string `json:"text"`
	Mine      bool   `json:"mine"`
}

type pollView struct {
	ID        uuid.UUID    `json:"id"`
	Handle    string       `json:"handle"`
	AvatarURL string       `json:"avatar_url"`
	Verified  bool         `json:"verified"`
	Market    string       `json:"market"`
	Prompt    string       `json:"prompt"`
	Property  propertyView `json:"property"`
	CreatedAt string       `json:"created_at"`
	ClosesAt  string       `json:"closes_at"`
	DaysLeft  int          `json:"days_left"`
	Closed    bool         `json:"closed"`
	// Counts leave out the viewer's own vote; DealPoll adds `pick` itself.
	Counts   countsView   `json:"counts"`
	Pick     Answer       `json:"pick"`
	MyReason string       `json:"my_reason"`
	Reasons  []reasonView `json:"reasons"`
}

func toPollView(poll Poll, viewer uuid.UUID, now time.Time) pollView {
	counts := poll.Counts.Without(poll.Mine)
	reasons := make([]reasonView, 0, len(poll.Reasons))
	for _, reason := range poll.Reasons {
		reasons = append(reasons, reasonView{
			Handle:    reason.Handle,
			AvatarURL: reason.AvatarURL,
			Answer:    reason.Answer,
			Text:      reason.Text,
			Mine:      viewer != uuid.Nil && reason.AccountID == viewer,
		})
	}
	return pollView{
		ID:        poll.ID,
		Handle:    poll.AuthorHandle,
		AvatarURL: poll.AuthorAvatar,
		// No owner verification exists yet, so nobody carries the seal.
		Verified: false,
		Market:   poll.Market,
		Prompt:   poll.Prompt,
		Property: propertyView{
			ListingID:     poll.Property.ListingID,
			Image:         poll.Property.Image,
			ImageAlt:      poll.Property.ImageAlt,
			Price:         poll.Property.Price,
			OriginalPrice: poll.Property.OriginalPrice,
			Specs:         poll.Property.Specs,
		},
		CreatedAt: poll.CreatedAt.UTC().Format(time.RFC3339),
		ClosesAt:  poll.ClosesAt.UTC().Format(time.RFC3339),
		DaysLeft:  poll.DaysLeft(now),
		Closed:    poll.Closed(now),
		Counts:    countsView{Buy: counts.Buy, Pass: counts.Pass, Counter: counts.Counter},
		Pick:      poll.Mine,
		MyReason:  poll.MyReason,
		Reasons:   reasons,
	}
}

// List handles GET /api/v1/deal-polls?market=PHX&limit=20.
func (handler *HTTPHandler) List(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	polls, err := handler.polls.List(r.Context(), viewer, r.URL.Query().Get("market"), limit)
	if err != nil {
		writePollError(w, "list deal polls", err)
		return
	}
	now := handler.polls.Now()
	views := make([]pollView, 0, len(polls))
	for _, poll := range polls {
		views = append(views, toPollView(poll, viewer, now))
	}
	writeJSON(w, http.StatusOK, map[string]any{"polls": views})
}

// Get handles GET /api/v1/deal-polls/{id}.
func (handler *HTTPHandler) Get(w http.ResponseWriter, r *http.Request) {
	viewer, _ := accounts.UserID(r.Context())
	id, ok := pathID(w, r)
	if !ok {
		return
	}
	poll, err := handler.polls.Get(r.Context(), viewer, id)
	handler.writePoll(w, http.StatusOK, "get deal poll", poll, viewer, err)
}

type createRequest struct {
	Market   string       `json:"market"`
	Prompt   string       `json:"prompt"`
	Property propertyView `json:"property"`
	Days     int          `json:"days"`
}

// Create handles POST /api/v1/deal-polls.
func (handler *HTTPHandler) Create(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	var request createRequest
	if !decodeJSON(w, r, &request) {
		return
	}
	poll, err := handler.polls.Create(r.Context(), actor, NewPoll{
		Market: request.Market,
		Prompt: request.Prompt,
		Days:   request.Days,
		Property: Property{
			ListingID:     request.Property.ListingID,
			Image:         request.Property.Image,
			ImageAlt:      request.Property.ImageAlt,
			Price:         request.Property.Price,
			OriginalPrice: request.Property.OriginalPrice,
			Specs:         request.Property.Specs,
		},
	})
	handler.writePoll(w, http.StatusCreated, "create deal poll", poll, actor, err)
}

// Delete handles DELETE /api/v1/deal-polls/{id}. Only the author may.
func (handler *HTTPHandler) Delete(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	id, ok := pathID(w, r)
	if !ok {
		return
	}
	if err := handler.polls.Delete(r.Context(), actor, id); err != nil {
		writePollError(w, "delete deal poll", err)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

// Vote handles PUT /api/v1/deal-polls/{id}/vote {"answer": "buy"}.
func (handler *HTTPHandler) Vote(w http.ResponseWriter, r *http.Request) {
	actor, id, ok := actorAndID(w, r)
	if !ok {
		return
	}
	var request struct {
		Answer Answer `json:"answer"`
	}
	if !decodeJSON(w, r, &request) {
		return
	}
	poll, err := handler.polls.Vote(r.Context(), actor, id, request.Answer)
	handler.writePoll(w, http.StatusOK, "vote on deal poll", poll, actor, err)
}

// Unvote handles DELETE /api/v1/deal-polls/{id}/vote.
func (handler *HTTPHandler) Unvote(w http.ResponseWriter, r *http.Request) {
	actor, id, ok := actorAndID(w, r)
	if !ok {
		return
	}
	poll, err := handler.polls.Unvote(r.Context(), actor, id)
	handler.writePoll(w, http.StatusOK, "unvote deal poll", poll, actor, err)
}

// SetReason handles PUT /api/v1/deal-polls/{id}/reason {"text": "..."}.
func (handler *HTTPHandler) SetReason(w http.ResponseWriter, r *http.Request) {
	actor, id, ok := actorAndID(w, r)
	if !ok {
		return
	}
	var request struct {
		Text string `json:"text"`
	}
	if !decodeJSON(w, r, &request) {
		return
	}
	poll, err := handler.polls.SetReason(r.Context(), actor, id, request.Text)
	handler.writePoll(w, http.StatusOK, "save deal poll reason", poll, actor, err)
}

func (handler *HTTPHandler) writePoll(w http.ResponseWriter, status int, action string, poll Poll, viewer uuid.UUID, err error) {
	if err != nil {
		writePollError(w, action, err)
		return
	}
	writeJSON(w, status, map[string]any{"poll": toPollView(poll, viewer, handler.polls.Now())})
}

func writePollError(w http.ResponseWriter, action string, err error) {
	switch {
	case errors.Is(err, ErrInvalid):
		writeError(w, http.StatusBadRequest, err.Error())
	case errors.Is(err, ErrNotFound):
		writeError(w, http.StatusNotFound, "not found")
	case errors.Is(err, ErrClosed), errors.Is(err, ErrNoVote), errors.Is(err, ErrProfileMissing):
		writeError(w, http.StatusConflict, err.Error())
	default:
		slog.Error("Deal poll request failed", "action", action, "error", err)
		writeError(w, http.StatusInternalServerError, "something went wrong")
	}
}

func requireActor(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	actor, ok := accounts.UserID(r.Context())
	if !ok {
		writeError(w, http.StatusUnauthorized, "authentication required")
	}
	return actor, ok
}

func pathID(w http.ResponseWriter, r *http.Request) (uuid.UUID, bool) {
	id, err := uuid.Parse(r.PathValue("id"))
	if err != nil {
		writeError(w, http.StatusNotFound, "not found")
		return uuid.Nil, false
	}
	return id, true
}

func actorAndID(w http.ResponseWriter, r *http.Request) (uuid.UUID, uuid.UUID, bool) {
	actor, ok := requireActor(w, r)
	if !ok {
		return uuid.Nil, uuid.Nil, false
	}
	id, ok := pathID(w, r)
	return actor, id, ok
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
