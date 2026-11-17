package live

import (
	"context"
	"fmt"
	"log/slog"
	"sort"
	"sync"
	"time"
)

const statusTTL = time.Minute

type LiveService struct {
	source VideoSource
	store  ChannelVideoStore
	now    func() time.Time

	mu        sync.Mutex
	status    Status
	videos    []Video
	checkedAt time.Time
}

const MaxVideos = 15

func NewLiveService(source VideoSource, store ChannelVideoStore) *LiveService {
	return &LiveService{source: source, store: store, now: time.Now}
}

func (service *LiveService) Status(ctx context.Context) Status {
	service.mu.Lock()
	defer service.mu.Unlock()
	service.refresh(ctx)
	return service.status
}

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

func (service *LiveService) refresh(ctx context.Context) {
	now := service.now()
	if !service.checkedAt.IsZero() && now.Sub(service.checkedAt) < statusTTL {
		return
	}
	service.checkedAt = now

	uploads, err := service.source.RecentUploads(ctx)
	if err != nil {
		slog.Error("Check YouTube live status", "error", err)
		return
	}
	if uploads.PlaylistID == "" {
		service.status, service.videos = Status{}, nil
		return
	}
	fetched, err := service.fetchUnstored(ctx, uploads)
	if err != nil {
		slog.Error("Check YouTube live status", "error", err)
		return
	}
	service.status = liveStatus(fetched)
	done := finishedVideos(fetched)
	if err := service.store.SaveChannelVideos(ctx, uploads.PlaylistID, done, now); err != nil {
		slog.Error("Save channel videos", "error", err)
	}
	stored, err := service.store.ChannelVideos(ctx, uploads.PlaylistID, MaxVideos)
	if err != nil {
		slog.Error("Read channel videos", "error", err)
		stored = mergeVideos(done, service.videos)
	}
	service.videos = newestFirst(stored)
}

func (service *LiveService) fetchUnstored(ctx context.Context, uploads ChannelUploads) ([]Video, error) {
	ids := make([]string, 0, len(uploads.Videos))
	shorts := map[string]bool{}
	for _, video := range uploads.Videos {
		ids = append(ids, video.ID)
		shorts[video.ID] = video.Short
	}
	stored, err := service.store.StoredChannelVideoIDs(ctx, uploads.PlaylistID, ids)
	if err != nil {
		slog.Error("Read stored channel videos", "error", err)
		stored = map[string]bool{}
	}
	pending := make([]string, 0, len(ids))
	for _, id := range ids {
		if !stored[id] {
			pending = append(pending, id)
		}
	}
	if len(pending) == 0 {
		return nil, nil
	}
	videos, err := service.source.Videos(ctx, pending)
	if err != nil {
		return nil, err
	}
	for index := range videos {
		videos[index].Short = shorts[videos[index].ID]
	}
	return videos, nil
}

func finishedVideos(videos []Video) []Video {
	done := make([]Video, 0, len(videos))
	for _, video := range videos {
		if finished(video) {
			done = append(done, video)
		}
	}
	return done
}

func mergeVideos(fresh, previous []Video) []Video {
	seen := map[string]bool{}
	merged := make([]Video, 0, len(fresh)+len(previous))
	for _, video := range append(append([]Video{}, fresh...), previous...) {
		if seen[video.ID] {
			continue
		}
		seen[video.ID] = true
		merged = append(merged, video)
	}
	return merged
}

func newestFirst(videos []Video) []Video {
	sorted := append([]Video{}, videos...)
	sort.SliceStable(sorted, func(i, j int) bool { return sorted[i].PublishedAt.After(sorted[j].PublishedAt) })
	return sorted
}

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
