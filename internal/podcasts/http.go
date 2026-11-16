package podcasts

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"time"
)

// UseCases is what the podcast routes need. Service satisfies it.
type UseCases interface {
	Shows(ctx context.Context) ([]Show, map[string]*Episode)
	Episodes(ctx context.Context, showID string, limit int) (Show, []Episode, error)
}

// HTTPHandler owns the /api/v1/podcasts routes.
type HTTPHandler struct{ podcasts UseCases }

// NewHTTPHandler returns a handler backed by podcasts.
func NewHTTPHandler(podcasts UseCases) *HTTPHandler { return &HTTPHandler{podcasts: podcasts} }

type episodeView struct {
	ID          string `json:"id"`
	ShowID      string `json:"show_id"`
	Show        string `json:"show"`
	Title       string `json:"title"`
	Summary     string `json:"summary"`
	Length      string `json:"length"`       // "38:12"; "" when the feed doesn't say
	PublishedAt string `json:"published_at"` // RFC 3339; "" when the feed doesn't say
	AudioURL    string `json:"audio_url"`
	Link        string `json:"link"`
	Tone        string `json:"tone"`
	Icon        string `json:"icon"`
}

type showView struct {
	ID     string       `json:"id"`
	Name   string       `json:"name"`
	Note   string       `json:"note"`
	Tone   string       `json:"tone"`
	Icon   string       `json:"icon"`
	Latest *episodeView `json:"latest"`
}

func toEpisodeView(show Show, episode Episode) episodeView {
	view := episodeView{
		ID:       episode.ID,
		ShowID:   show.ID,
		Show:     show.Name,
		Title:    episode.Title,
		Summary:  episode.Summary,
		Length:   formatLength(episode.Duration),
		AudioURL: episode.AudioURL,
		Link:     episode.Link,
		Tone:     show.Tone,
		Icon:     show.Icon,
	}
	if !episode.PublishedAt.IsZero() {
		view.PublishedAt = episode.PublishedAt.UTC().Format(time.RFC3339)
	}
	return view
}

// List handles GET /api/v1/podcasts: every show with its newest episode,
// plus the newest episode overall. Public, always 200 - a feed that can't
// be read just shows no episodes.
func (handler *HTTPHandler) List(w http.ResponseWriter, r *http.Request) {
	shows, latest := handler.podcasts.Shows(r.Context())
	views := make([]showView, 0, len(shows))
	var newest *episodeView
	var newestAt time.Time
	for _, show := range shows {
		view := showView{ID: show.ID, Name: show.Name, Note: show.Note, Tone: show.Tone, Icon: show.Icon}
		if episode := latest[show.ID]; episode != nil {
			ev := toEpisodeView(show, *episode)
			view.Latest = &ev
			if newest == nil || episode.PublishedAt.After(newestAt) {
				newest, newestAt = &ev, episode.PublishedAt
			}
		}
		views = append(views, view)
	}
	w.Header().Set("Cache-Control", "public, max-age=300")
	writeJSON(w, http.StatusOK, map[string]any{"shows": views, "latest": newest})
}

// Episodes handles GET /api/v1/podcasts/{show}/episodes?limit=20.
func (handler *HTTPHandler) Episodes(w http.ResponseWriter, r *http.Request) {
	limit, _ := strconv.Atoi(r.URL.Query().Get("limit"))
	show, episodes, err := handler.podcasts.Episodes(r.Context(), r.PathValue("show"), limit)
	if errors.Is(err, ErrUnknownShow) {
		writeJSON(w, http.StatusNotFound, map[string]string{"error": "unknown show"})
		return
	}
	views := make([]episodeView, 0, len(episodes))
	for _, episode := range episodes {
		views = append(views, toEpisodeView(show, episode))
	}
	w.Header().Set("Cache-Control", "public, max-age=300")
	writeJSON(w, http.StatusOK, map[string]any{"show": show.ID, "episodes": views})
}

// formatLength writes "38:12" or "1:02:05"; "" for 0.
func formatLength(duration time.Duration) string {
	if duration <= 0 {
		return ""
	}
	seconds := int(duration / time.Second)
	hours, minutes, secs := seconds/3600, seconds/60%60, seconds%60
	if hours > 0 {
		return fmt.Sprintf("%d:%02d:%02d", hours, minutes, secs)
	}
	return fmt.Sprintf("%d:%02d", minutes, secs)
}

func writeJSON(w http.ResponseWriter, status int, body any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(body)
}
