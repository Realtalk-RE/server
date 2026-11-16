package live

import (
	"context"
	"fmt"
	"log/slog"
	"sort"
	"sync"
	"time"
)

// statusTTL is how long one YouTube check answers every request. At one
// check a minute the poll costs ~1,440 quota units a day (of 10,000).
const statusTTL = time.Minute

// LiveService reports whether the channel is live, checking YouTube at most
// once per statusTTL however many visitors ask.
type LiveService struct {
	source VideoSource
	now    func() time.Time

	mu        sync.Mutex
	status    Status
	videos    []Video
	checkedAt time.Time
}

// MaxVideos bounds GET /api/v1/videos; the uploads feed lists 15 at most.
const MaxVideos = 15

// NewLiveService returns a service backed by source.
func NewLiveService(source VideoSource) *LiveService {
	return &LiveService{source: source, now: time.Now}
}

// Status returns the channel's live status. A failed check is logged and
// reported as the last known status (not live, before any success), and is
// not retried until statusTTL passes, so a YouTube outage can't turn into a
// request storm.
func (service *LiveService) Status(ctx context.Context) Status {
	service.mu.Lock()
	defer service.mu.Unlock()
	service.refresh(ctx)
	return service.status
}

// Videos returns the channel's finished videos, newest first, from the same
// once-per-statusTTL check the live banner uses - no extra YouTube quota.
func (service *LiveService) Videos(ctx context.Context, limit int) []VideoItem {
	service.mu.Lock()
	defer service.mu.Unlock()
	service.refresh(ctx)
	if limit <= 0 || limit > MaxVideos {
		limit = MaxVideos
	}
	items := make([]VideoItem, 0, limit)
	for _, video := range service.videos {
		if len(items) == limit {
			break
		}
		if !finished(video) || video.Short || tooShortForLongForm(video) {
			continue
		}
		items = append(items, toVideoItem(video))
	}
	return items
}

// refresh re-checks YouTube when the last check is older than statusTTL.
// The caller holds mu.
func (service *LiveService) refresh(ctx context.Context) {
	now := service.now()
	if !service.checkedAt.IsZero() && now.Sub(service.checkedAt) < statusTTL {
		return
	}
	service.checkedAt = now

	videos, err := service.source.RecentVideos(ctx)
	if err != nil {
		slog.Error("Check YouTube live status", "error", err)
		return
	}
	service.status = liveStatus(videos)
	service.videos = append([]Video{}, videos...)
	sort.SliceStable(service.videos, func(i, j int) bool {
		return service.videos[i].PublishedAt.After(service.videos[j].PublishedAt)
	})
}

// finished is an ordinary upload, or a stream that has ended.
func finished(video Video) bool {
	switch video.State {
	case BroadcastUpcoming:
		return false
	case BroadcastLive:
		return !video.EndedAt.IsZero()
	default:
		return true
	}
}

const minLongFormDuration = 3 * time.Minute

func tooShortForLongForm(video Video) bool {
	return video.Duration > 0 && video.Duration < minLongFormDuration
}

func toVideoItem(video Video) VideoItem {
	item := VideoItem{
		ID:        video.ID,
		Title:     video.Title,
		URL:       "https://www.youtube.com/watch?v=" + video.ID,
		Thumbnail: video.ThumbnailURL,
		Duration:  formatDuration(video.Duration),
	}
	if !video.PublishedAt.IsZero() {
		item.PublishedAt = video.PublishedAt.UTC().Format(time.RFC3339)
	}
	return item
}

// formatDuration writes "12:48" or "1:02:05"; "" for 0.
func formatDuration(duration time.Duration) string {
	if duration <= 0 {
		return ""
	}
	seconds := int(duration.Round(time.Second) / time.Second)
	hours, minutes, secs := seconds/3600, seconds/60%60, seconds%60
	if hours > 0 {
		return fmt.Sprintf("%d:%02d:%02d", hours, minutes, secs)
	}
	return fmt.Sprintf("%d:%02d", minutes, secs)
}

// liveStatus picks the stream that is on air right now, if any: YouTube
// says it's live, it has started, and it hasn't ended.
func liveStatus(videos []Video) Status {
	for _, video := range videos {
		if video.State != BroadcastLive || video.StartedAt.IsZero() || !video.EndedAt.IsZero() {
			continue
		}
		return Status{
			Live:      true,
			Title:     video.Title,
			Channel:   video.Channel,
			URL:       "https://www.youtube.com/watch?v=" + video.ID,
			Viewers:   video.Viewers,
			Thumbnail: video.ThumbnailURL,
		}
	}
	return Status{}
}
