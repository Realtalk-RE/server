package podcasts

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"
)

func fakeYouTube(t *testing.T) *httptest.Server {
	t.Helper()
	return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		switch r.URL.Path {
		case "/playlistItems":
			if r.URL.Query().Get("pageToken") == "" {
				fmt.Fprint(w, `{"nextPageToken":"p2","items":[
					{"contentDetails":{"videoId":"long"},"status":{"privacyStatus":"public"}},
					{"contentDetails":{"videoId":"clip"},"status":{"privacyStatus":"public"}},
					{"contentDetails":{"videoId":"hidden"},"status":{"privacyStatus":"private"}}]}`)
				return
			}
			fmt.Fprint(w, `{"items":[
				{"contentDetails":{"videoId":"long"},"status":{"privacyStatus":"public"}},
				{"contentDetails":{"videoId":"live"},"status":{"privacyStatus":"public"}}]}`)
		case "/videos":
			if got := r.URL.Query().Get("id"); got != "long,clip,live" {
				t.Errorf("videos ids = %q", got)
			}
			fmt.Fprint(w, `{"items":[
				{"id":"long","snippet":{"title":"Mortgage Monday","description":"Rates explained.","channelTitle":"RealTalk","publishedAt":"2026-11-10T12:00:00Z","liveBroadcastContent":"none","thumbnails":{"medium":{"url":"https://i.ytimg.com/md.jpg"},"high":{"url":"https://i.ytimg.com/h.jpg"},"maxres":{"url":"https://i.ytimg.com/m.jpg"}}},"contentDetails":{"duration":"PT41M5S"}},
				{"id":"clip","snippet":{"title":"Clip","publishedAt":"2026-11-11T12:00:00Z","liveBroadcastContent":"none"},"contentDetails":{"duration":"PT1M5S"}},
				{"id":"live","snippet":{"title":"Live","publishedAt":"2026-11-12T12:00:00Z","liveBroadcastContent":"upcoming"},"contentDetails":{"duration":"P0D"}},
				{"id":"odd","snippet":{"title":"Odd","liveBroadcastContent":"premiere"},"contentDetails":{"duration":"PT9M"}}]}`)
		default:
			http.NotFound(w, r)
		}
	}))
}

func TestYouTubeReaderListsEachPublicVideoOnce(t *testing.T) {
	server := fakeYouTube(t)
	defer server.Close()
	reader := NewYouTubePlaylistReader("key")
	reader.baseURL = server.URL

	ids, err := reader.PlaylistVideoIDs(context.Background(), "PL1")
	if err != nil {
		t.Fatal(err)
	}
	if strings.Join(ids, ",") != "long,clip,live" {
		t.Fatalf("ids = %v", ids)
	}
}

func TestYouTubeReaderReadsVideoDetailsAndDropsUnknownStates(t *testing.T) {
	server := fakeYouTube(t)
	defer server.Close()
	reader := NewYouTubePlaylistReader("key")
	reader.baseURL = server.URL

	videos, err := reader.Videos(context.Background(), []string{"long", "clip", "live"})
	if err != nil {
		t.Fatal(err)
	}
	if len(videos) != 3 {
		t.Fatalf("videos = %+v, want the three known broadcast states", videos)
	}
	got := videos[0]
	if got.ID != "long" || got.ChannelTitle != "RealTalk" || got.Duration != 41*time.Minute+5*time.Second ||
		got.State != BroadcastNone || got.ThumbnailURL != "https://i.ytimg.com/md.jpg" || got.LargeThumbnailURL != "https://i.ytimg.com/m.jpg" {
		t.Fatalf("video = %+v", got)
	}
	if videos[2].State != BroadcastUpcoming {
		t.Fatalf("live = %+v", videos[2])
	}
}

func TestYouTubeReaderWithoutKeyIsDisabled(t *testing.T) {
	reader := NewYouTubePlaylistReader("")
	if _, err := reader.PlaylistVideoIDs(context.Background(), "PL1"); !errors.Is(err, ErrYouTubeDisabled) {
		t.Fatalf("PlaylistVideoIDs err = %v", err)
	}
	if _, err := reader.Videos(context.Background(), []string{"a"}); !errors.Is(err, ErrYouTubeDisabled) {
		t.Fatalf("Videos err = %v", err)
	}
}

func TestTruncateRunesKeepsWholeCharacters(t *testing.T) {
	if got := truncateRunes("héllo", 2); got != "hé" {
		t.Fatalf("truncateRunes = %q", got)
	}
	if got := truncateRunes("hi", 5); got != "hi" {
		t.Fatalf("truncateRunes = %q", got)
	}
}

func TestDefaultShowsAreDavidGreenePlaylists(t *testing.T) {
	shows, err := DefaultShows()
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, show := range shows {
		if show.PlaylistID == "" {
			t.Fatalf("%s has no playlist", show.ID)
		}
		names = append(names, show.Name)
	}
	want := "All episodes,The David Greene Show,Mortgage Monday,Real Talk Real Estate,Real Talk Realtor"
	if strings.Join(names, ",") != want {
		t.Fatalf("names = %v", names)
	}
}
