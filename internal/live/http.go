package live

import (
	"context"
	"encoding/json"
	"net/http"
	"strconv"
)

// StatusReporter is what the live and videos routes need. LiveService
// satisfies it.
type StatusReporter interface {
	Status(ctx context.Context) Status
	Videos(ctx context.Context, limit int) []VideoItem
}

// Videos handles GET /api/v1/videos?limit=3. Public, and always 200: with
// YouTube unreachable or unconfigured the list is simply empty.
func (handler *HTTPHandler) Videos(w http.ResponseWriter, r *http.Request) {
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "public, max-age=60")
	_ = json.NewEncoder(w).Encode(map[string]any{"videos": handler.live.Videos(r.Context(), limit)})
}

// HTTPHandler owns GET /api/v1/live.
type HTTPHandler struct {
	live StatusReporter
}

// NewHTTPHandler returns a handler backed by live.
func NewHTTPHandler(live StatusReporter) *HTTPHandler {
	return &HTTPHandler{live: live}
}

// Status handles GET /api/v1/live. It is public (the masthead shows it signed
// out) and always answers 200: when YouTube can't be reached the answer is
// simply "not live", and the banner stays hidden.
func (handler *HTTPHandler) Status(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "public, max-age=30")
	_ = json.NewEncoder(w).Encode(handler.live.Status(r.Context()))
}
