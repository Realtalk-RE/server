package listings

import (
	"context"
	"errors"
	"net/http"
	"net/http/httptest"
	"testing"
)

func censusServer(t *testing.T, status int, body string) *CensusGeocoder {
	t.Helper()
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Query().Get("address") == "" || r.URL.Query().Get("format") != "json" {
			t.Errorf("query = %s", r.URL.RawQuery)
		}
		w.WriteHeader(status)
		_, _ = w.Write([]byte(body))
	}))
	t.Cleanup(server.Close)
	geocoder := NewCensusGeocoder()
	geocoder.baseURL = server.URL
	return geocoder
}

func TestCensusGeocodeReadsTheFirstMatch(t *testing.T) {
	body := `{"result":{"addressMatches":[{"matchedAddress":"1234 E MAIN ST, MESA, AZ, 85201",
		"coordinates":{"x":-111.79,"y":33.415},
		"addressComponents":{"city":"MESA","state":"AZ","zip":"85201"}}]}}`
	place, err := censusServer(t, http.StatusOK, body).Geocode(context.Background(), "1234 E Main St, Mesa, AZ")
	if err != nil {
		t.Fatal(err)
	}
	if place.Latitude != 33.415 || place.Longitude != -111.79 || place.City != "Mesa" ||
		place.State != "AZ" || place.Title != "1234 E MAIN ST" {
		t.Fatalf("place = %+v", place)
	}
}

func TestCensusGeocodeWithNoMatchIsNotFound(t *testing.T) {
	_, err := censusServer(t, http.StatusOK, `{"result":{"addressMatches":[]}}`).Geocode(context.Background(), "nowhere")
	if !errors.Is(err, ErrNotFound) {
		t.Fatalf("err = %v", err)
	}
}

func TestCensusGeocodeServerErrorIsNotNotFound(t *testing.T) {
	_, err := censusServer(t, http.StatusBadGateway, `oops`).Geocode(context.Background(), "x")
	if err == nil || errors.Is(err, ErrNotFound) {
		t.Fatalf("err = %v", err)
	}
}
