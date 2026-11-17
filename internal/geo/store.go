package geo

import (
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"
)

const (
	bigDataCloudURL     = "https://api.bigdatacloud.net/data/reverse-geocode-client"
	bigDataCloudTimeout = 5 * time.Second
	regionCodeSeparator = "-"
)

type BigDataCloudPlaceSource struct {
	endpoint   string
	httpClient *http.Client
}

func NewBigDataCloudPlaceSource() *BigDataCloudPlaceSource {
	return &BigDataCloudPlaceSource{
		endpoint:   bigDataCloudURL,
		httpClient: &http.Client{Timeout: bigDataCloudTimeout},
	}
}

type bigDataCloudReply struct {
	City                     string `json:"city"`
	Locality                 string `json:"locality"`
	PrincipalSubdivisionCode string `json:"principalSubdivisionCode"`
	CountryCode              string `json:"countryCode"`
}

func regionOf(subdivisionCode string) string {
	_, region, found := strings.Cut(subdivisionCode, regionCodeSeparator)
	if !found {
		return ""
	}
	return region
}

func placeFrom(reply bigDataCloudReply) Place {
	city := reply.City
	if city == "" {
		city = reply.Locality
	}
	return Place{
		City:        city,
		Region:      regionOf(reply.PrincipalSubdivisionCode),
		CountryCode: reply.CountryCode,
	}
}

func (source *BigDataCloudPlaceSource) PlaceAt(ctx context.Context, at Coordinates) (Place, error) {
	query := url.Values{}
	query.Set("latitude", strconv.FormatFloat(at.Latitude, 'f', -1, 64))
	query.Set("longitude", strconv.FormatFloat(at.Longitude, 'f', -1, 64))
	query.Set("localityLanguage", "en")

	request, err := http.NewRequestWithContext(ctx, http.MethodGet, source.endpoint+"?"+query.Encode(), nil)
	if err != nil {
		return Place{}, fmt.Errorf("build request: %w", err)
	}
	response, err := source.httpClient.Do(request)
	if err != nil {
		return Place{}, fmt.Errorf("reverse geocode: %w", err)
	}
	defer response.Body.Close()
	if response.StatusCode != http.StatusOK {
		return Place{}, fmt.Errorf("reverse geocode: status %d", response.StatusCode)
	}
	var reply bigDataCloudReply
	if err := json.NewDecoder(response.Body).Decode(&reply); err != nil {
		return Place{}, fmt.Errorf("decode reverse geocode: %w", err)
	}
	return placeFrom(reply), nil
}
