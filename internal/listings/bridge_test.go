package listings

import (
	"context"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
)

func bridgeServer(t *testing.T, body string, status int) (*BridgePhotos, *http.Request) {
	t.Helper()
	var seen http.Request
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		seen = *r.Clone(r.Context())
		w.WriteHeader(status)
		_, _ = w.Write([]byte(body))
	}))
	t.Cleanup(server.Close)
	photos := NewBridgePhotos(BridgeConfig{Token: "tok", Dataset: "test"})
	photos.baseURL = server.URL
	return photos, &seen
}

func TestBridgePhotoPicksThePreferredPhoto(t *testing.T) {
	body := `{"value":[{"Media":[
		{"MediaURL":"https://photos.bridgedataoutput.com/b.jpg","Order":2,"MediaCategory":"Photo"},
		{"MediaURL":"https://photos.bridgedataoutput.com/c.jpg","Order":1,"MediaCategory":"Photo","PreferredPhotoYN":true},
		{"MediaURL":"https://photos.bridgedataoutput.com/tour","Order":0,"MediaCategory":"Virtual Tour"}
	]}]}`
	photos, seen := bridgeServer(t, body, http.StatusOK)
	got, err := photos.FindPhoto(context.Background(), "1234 E Main St", "85201")
	if err != nil || got != "https://photos.bridgedataoutput.com/c.jpg" {
		t.Fatalf("photo = %q err = %v", got, err)
	}
	if seen.Header.Get("Authorization") != "Bearer tok" {
		t.Fatalf("authorization = %q", seen.Header.Get("Authorization"))
	}
	filter := seen.URL.Query().Get("$filter")
	if !strings.Contains(filter, "startswith(UnparsedAddress,'1234 E Main St')") || !strings.Contains(filter, "PostalCode eq '85201'") {
		t.Fatalf("filter = %q", filter)
	}
}

func TestBridgePhotoFallsBackToLowestOrder(t *testing.T) {
	body := `{"value":[{"Media":[
		{"MediaURL":"https://photos.bridgedataoutput.com/b.jpg","Order":2},
		{"MediaURL":"https://photos.bridgedataoutput.com/a.jpg","Order":1}
	]}]}`
	photos, _ := bridgeServer(t, body, http.StatusOK)
	got, err := photos.FindPhoto(context.Background(), "1 Main St", "")
	if err != nil || got != "https://photos.bridgedataoutput.com/a.jpg" {
		t.Fatalf("photo = %q err = %v", got, err)
	}
}

func TestBridgePhotoEscapesQuotesInTheStreet(t *testing.T) {
	photos, seen := bridgeServer(t, `{"value":[]}`, http.StatusOK)
	_, _ = photos.FindPhoto(context.Background(), "5 O'Neil Rd", "")
	if !strings.Contains(seen.URL.Query().Get("$filter"), "'5 O''Neil Rd'") {
		t.Fatalf("filter = %q", seen.URL.Query().Get("$filter"))
	}
}

func TestBridgePhotoReportsNoMatch(t *testing.T) {
	photos, _ := bridgeServer(t, `{"value":[]}`, http.StatusOK)
	if _, err := photos.FindPhoto(context.Background(), "1 Main St", ""); err == nil {
		t.Fatal("want an error when no property matches")
	}
}

func TestBridgePhotoRejectsHostsOutsideTheAllowList(t *testing.T) {
	body := `{"value":[{"Media":[{"MediaURL":"https://evil.example.com/a.jpg","Order":1}]}]}`
	photos, _ := bridgeServer(t, body, http.StatusOK)
	if _, err := photos.FindPhoto(context.Background(), "1 Main St", ""); err == nil {
		t.Fatal("want an error for a photo on an unlisted host")
	}
}

func TestBridgePhotoReportsFailedRequest(t *testing.T) {
	photos, _ := bridgeServer(t, `{}`, http.StatusUnauthorized)
	if _, err := photos.FindPhoto(context.Background(), "1 Main St", ""); err == nil {
		t.Fatal("want an error for a rejected token")
	}
}

func TestBridgeIsOffWithoutCredentials(t *testing.T) {
	if NewBridgePhotos(BridgeConfig{Token: "tok"}) != nil || NewBridgePhotos(BridgeConfig{Dataset: "d"}) != nil {
		t.Fatal("want nil without both token and dataset")
	}
}

type fakePhotos struct {
	image string
	err   error
	asked [][2]string
}

func (photos *fakePhotos) FindPhoto(ctx context.Context, street, zipCode string) (string, error) {
	photos.asked = append(photos.asked, [2]string{street, zipCode})
	return photos.image, photos.err
}

func TestLookupPrefersTheMLSPhotoOverThePage(t *testing.T) {
	link := "https://www.zillow.com/homedetails/1234-E-Main-St-Mesa-AZ-85201/12345_zpid/"
	sale := &fakeSale{rent: 2450, byAddress: map[string]Listing{"1234 E Main St Mesa, AZ 85201": mesaLookupFixture()}}
	pages := &fakeImages{image: "https://photos.zillowstatic.com/page.jpg"}
	mls := &fakePhotos{image: "https://photos.bridgedataoutput.com/mls.jpg"}
	draft, err := NewService(sale, &fakeStore{}).WithImageFinder(pages).WithPhotos(mls).Lookup(context.Background(), link)
	if err != nil {
		t.Fatal(err)
	}
	if draft.ImageURL != mls.image || len(pages.asked) != 0 || len(mls.asked) != 1 {
		t.Fatalf("image = %q page asks = %v mls asks = %v", draft.ImageURL, pages.asked, mls.asked)
	}
}

func TestLookupFallsBackToThePageWhenTheMLSHasNoPhoto(t *testing.T) {
	link := "https://www.zillow.com/homedetails/1234-E-Main-St-Mesa-AZ-85201/12345_zpid/"
	sale := &fakeSale{rent: 2450, byAddress: map[string]Listing{"1234 E Main St Mesa, AZ 85201": mesaLookupFixture()}}
	pages := &fakeImages{image: "https://photos.zillowstatic.com/page.jpg"}
	mls := &fakePhotos{err: errImageNotOffered}
	draft, err := NewService(sale, &fakeStore{}).WithImageFinder(pages).WithPhotos(mls).Lookup(context.Background(), link)
	if err != nil || draft.ImageURL != pages.image {
		t.Fatalf("image = %q err = %v", draft.ImageURL, err)
	}
}
