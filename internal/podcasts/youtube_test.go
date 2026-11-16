package podcasts

import (
	"context"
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
				{"id":"long","snippet":{"title":" Mortgage Monday ","description":"Rates explained.\n\nLinks below","publishedAt":"2026-11-10T12:00:00Z","liveBroadcastContent":"none","thumbnails":{"high":{"url":"https://i.ytimg.com/h.jpg"},"maxres":{"url":"https://i.ytimg.com/m.jpg"}}},"contentDetails":{"duration":"PT41M5S"}},
				{"id":"clip","snippet":{"title":"Clip","publishedAt":"2026-11-11T12:00:00Z","liveBroadcastContent":"none"},"contentDetails":{"duration":"PT1M5S"}},
				{"id":"live","snippet":{"title":"Live","publishedAt":"2026-11-12T12:00:00Z","liveBroadcastContent":"upcoming"},"contentDetails":{"duration":"P0D"}}]}`)
		default:
			http.NotFound(w, r)
		}
	}))
}

func TestYouTubeReaderKeepsPublicFullLengthEpisodesOnce(t *testing.T) {
	server := fakeYouTube(t)
	defer server.Close()
	reader := NewYouTubePlaylistReader("key")
	reader.baseURL = server.URL

	episodes, err := reader.Episodes(context.Background(), Show{ID: "mm", PlaylistID: "PL1"})
	if err != nil {
		t.Fatal(err)
	}
	if len(episodes) != 1 {
		t.Fatalf("episodes = %+v, want only the long one", episodes)
	}
	got := episodes[0]
	if got.ID != "long" || got.ShowID != "mm" || got.Title != "Mortgage Monday" || got.Summary != "Rates explained." {
		t.Fatalf("episode = %+v", got)
	}
	if got.Duration != 41*time.Minute+5*time.Second || got.Thumbnail != "https://i.ytimg.com/m.jpg" || got.Link != "https://www.youtube.com/watch?v=long" {
		t.Fatalf("episode = %+v", got)
	}
}

func TestYouTubeReaderWithoutKeyReadsNothing(t *testing.T) {
	episodes, err := NewYouTubePlaylistReader("").Episodes(context.Background(), Show{PlaylistID: "PL1"})
	if err != nil || episodes != nil {
		t.Fatalf("episodes = %v, err = %v", episodes, err)
	}
}

func TestSourceReaderRoutesPlaylistShowsToYouTube(t *testing.T) {
	rss := &stubReader{episodes: map[string][]Episode{"a": {{ID: "rss"}}}}
	youtube := &stubReader{episodes: map[string][]Episode{"b": {{ID: "yt"}}}}
	reader := NewSourceReader(rss, youtube)

	fromFeed, _ := reader.Episodes(context.Background(), Show{ID: "a", FeedURL: "https://a/feed"})
	fromPlaylist, _ := reader.Episodes(context.Background(), Show{ID: "b", PlaylistID: "PL"})
	if fromFeed[0].ID != "rss" || fromPlaylist[0].ID != "yt" {
		t.Fatalf("feed = %v, playlist = %v", fromFeed, fromPlaylist)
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
