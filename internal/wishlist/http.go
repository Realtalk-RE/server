package wishlist

import (
	"context"
	"encoding/json"
	"errors"
	"io"
	"log/slog"
	"net/http"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
)

const maxRequestBytes = 8 << 10

type UseCases interface {
	List(ctx context.Context, actor uuid.UUID) ([]Item, error)
	Save(ctx context.Context, actor uuid.UUID, item Item) ([]Item, error)
	Remove(ctx context.Context, actor uuid.UUID, listingID string) ([]Item, error)
}

type HTTPHandler struct{ wishlist UseCases }

func NewHTTPHandler(wishlist UseCases) *HTTPHandler { return &HTTPHandler{wishlist: wishlist} }

func (handler *HTTPHandler) Routes(mux *http.ServeMux) {
	mux.HandleFunc("GET /api/v1/wishlist", handler.List)
	mux.HandleFunc("PUT /api/v1/wishlist/{listingID}", handler.Save)
	mux.HandleFunc("DELETE /api/v1/wishlist/{listingID}", handler.Remove)
}

type itemView struct {
	ListingID string    `json:"listing_id"`
	Market    Market    `json:"market"`
	Title     string    `json:"title"`
	Specs     string    `json:"specs"`
	Image     string    `json:"image"`
	Price     int       `json:"price"`
	SavedAt   time.Time `json:"saved_at"`
}

func toItemsView(items []Item) []itemView {
	view := make([]itemView, len(items))
	for index, item := range items {
		view[index] = itemView(item)
	}
	return view
}

func (handler *HTTPHandler) List(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	items, err := handler.wishlist.List(r.Context(), actor)
	writeItems(w, "list wishlist", items, err)
}

func (handler *HTTPHandler) Save(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	var request struct {
		Market Market `json:"market"`
		Title  string `json:"title"`
		Specs  string `json:"specs"`
		Image  string `json:"image"`
		Price  int    `json:"price"`
	}
	if !decodeJSON(w, r, &request) {
		return
	}
	items, err := handler.wishlist.Save(r.Context(), actor, Item{
		ListingID: r.PathValue("listingID"),
		Market:    request.Market,
		Title:     request.Title,
		Specs:     request.Specs,
		Image:     request.Image,
		Price:     request.Price,
	})
	writeItems(w, "save to wishlist", items, err)
}

func (handler *HTTPHandler) Remove(w http.ResponseWriter, r *http.Request) {
	actor, ok := requireActor(w, r)
	if !ok {
		return
	}
	items, err := handler.wishlist.Remove(r.Context(), actor, r.PathValue("listingID"))
	writeItems(w, "remove from wishlist", items, err)
}

func writeItems(w http.ResponseWriter, action string, items []Item, err error) {
	if errors.Is(err, ErrInvalid) {
		writeError(w, http.StatusBadRequest, err.Error())
		return
	}
	if errors.Is(err, ErrFull) {
		writeError(w, http.StatusConflict, "your wishlist is full, remove a home to save another")
		return
	}
	if err != nil {
		slog.Error("Wishlist request failed", "action", action, "error", err)
		writeError(w, http.StatusInternalServerError, "something went wrong")
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"items": toItemsView(items)})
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
