package listings

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
	"time"
)

const (
	censusGeocodeURL  = "https://geocoding.geo.census.gov/geocoder/locations/onelineaddress"
	censusBenchmark   = "Public_AR_Current"
	maxCensusBytes    = 1 << 20
	censusHTTPTimeout = 10 * time.Second
)

type Geocoder interface {
	Geocode(ctx context.Context, address string) (Place, error)
}

type Place struct {
	Address   string
	Title     string
	City      string
	State     string
	ZipCode   string
	Latitude  float64
	Longitude float64
}

type CensusGeocoder struct {
	baseURL    string
	httpClient *http.Client
}

func NewCensusGeocoder() *CensusGeocoder {
	return &CensusGeocoder{
		baseURL:    censusGeocodeURL,
		httpClient: &http.Client{Timeout: censusHTTPTimeout},
	}
}

type censusResponse struct {
	Result struct {
		AddressMatches []struct {
			MatchedAddress string `json:"matchedAddress"`
			Coordinates    struct {
				X float64 `json:"x"`
				Y float64 `json:"y"`
			} `json:"coordinates"`
			AddressComponents struct {
				FromAddress string `json:"fromAddress"`
				City        string `json:"city"`
				State       string `json:"state"`
				Zip         string `json:"zip"`
			} `json:"addressComponents"`
		} `json:"addressMatches"`
	} `json:"result"`
}

func (geocoder *CensusGeocoder) Geocode(ctx context.Context, address string) (Place, error) {
	query := url.Values{}
	query.Set("address", address)
	query.Set("benchmark", censusBenchmark)
	query.Set("format", "json")
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, geocoder.baseURL+"?"+query.Encode(), nil)
	if err != nil {
		return Place{}, err
	}
	request.Header.Set("Accept", "application/json")
	response, err := geocoder.httpClient.Do(request)
	if err != nil {
		return Place{}, fmt.Errorf("census geocode: %w", err)
	}
	defer func() { _ = response.Body.Close() }()
	if response.StatusCode != http.StatusOK {
		return Place{}, fmt.Errorf("census geocode: unexpected status %d", response.StatusCode)
	}
	var decoded censusResponse
	if err := json.NewDecoder(io.LimitReader(response.Body, maxCensusBytes)).Decode(&decoded); err != nil {
		return Place{}, fmt.Errorf("census geocode: %w", err)
	}
	if len(decoded.Result.AddressMatches) == 0 {
		return Place{}, ErrNotFound
	}
	match := decoded.Result.AddressMatches[0]
	if match.Coordinates.X == 0 && match.Coordinates.Y == 0 {
		return Place{}, ErrNotFound
	}
	title := strings.TrimSpace(strings.SplitN(match.MatchedAddress, ",", 2)[0])
	return Place{
		Address:   match.MatchedAddress,
		Title:     title,
		City:      titleCase(match.AddressComponents.City),
		State:     match.AddressComponents.State,
		ZipCode:   match.AddressComponents.Zip,
		Latitude:  match.Coordinates.Y,
		Longitude: match.Coordinates.X,
	}, nil
}

func titleCase(value string) string {
	words := strings.Fields(strings.ToLower(value))
	for i, word := range words {
		words[i] = strings.ToUpper(word[:1]) + word[1:]
	}
	return strings.Join(words, " ")
}
